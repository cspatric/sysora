# sysora-observers

Everything that watches a host is an `Observer`. The statistical detectors and the small trained models implement the same trait, run in the same `Pipeline`, and emit the same `Finding`s, so a model is one more observer next to the thresholds, not a separate system.

```text
samples ──▶ SeriesStore ──▶ Pipeline ──▶ findings ──▶ IncidentTracker ──▶ incidents
                              │
                              ├─ ThresholdObserver   limits and counter increases
                              ├─ ForecastObserver    time to exhaustion from a trend
                              ├─ AnomalyObserver     spikes against a robust baseline
                              ├─ ShiftObserver       sustained level changes (CUSUM)
                              └─ ModelObserver       a small model scoring a window of features
```

- Each round, every observer receives an `Update` with the time, the round's samples and the whole `SeriesStore`, and writes findings and derived samples to an `Output`.
- A finding goes through `Raised`, optionally `Updated` when its severity changes, and `Cleared`. `Episodes` implements the hysteresis that keeps one noisy round from flapping: a condition must hold for `raise_after` rounds to be raised and be absent for `clear_after` rounds to be cleared, and escalation is immediate.
- The `Pipeline` isolates observers. A panic is caught, reported as a `Fault`, and after three in a row the observer is disabled and the findings it had open are cleared, so one faulty model cannot take the agent down.
- `IncidentTracker` groups concurrent findings of the same domain (memory, cpu, storage, network, kernel, container, agent, other) into one incident that stays open through short recoveries.
- A `ModelObserver` also publishes its score as the `model.score` series, so thresholds, forecasts and other observers can watch a model like any other metric.
- A threshold rule can read `signal = "ewma"`, a time-weighted moving average with a `half_life`, or `signal = "quantile"`, an exact quantile of the retained points of a `window`; both are evaluated inside the uninterrupted segment of the series and skip the round while the history is too short.
- A `ModelObserver` can calibrate itself to its host (`HostCalibration`, opt-in): during a warm-up it keeps four bounded quantile sketches of its score, learns the lowest of their quantiles as a limit, freezes it, and from then on raises a finding only when the score is above both the limit and the pack threshold. `ObserversConfig::pipeline_with` takes a `ModelPolicy` (hysteresis, cooldown, calibration, restored state) and returns the `Restored` count; `Pipeline::calibration` and `Pipeline::learned` report the state to save. `pipeline` keeps the default behavior. See [per-host calibration](../../docs/observers.md#calibrating-a-model-per-host).

```rust
use sysora_event_engine::{SeriesStore, StoreLimits};
use sysora_observers::{
    Comparison, Domain, Observer, Output, Phase, ThresholdObserver, ThresholdRule, Update,
};
use sysora_telemetry::{Metric, Sample, Timestamp, Unit};

const MEMORY_USED: Metric = Metric::gauge("mem.used_percent", Unit::Percent);

let rule = ThresholdRule::new(
    "memory.high_usage",
    "Memory usage is high",
    "mem.used_percent",
    Domain::Memory,
    Comparison::Above,
)
.warn(90.0)
.crit(97.0)
.sustain(2, 2);
let mut observer = ThresholdObserver::new(vec![rule]);

let mut store = SeriesStore::new(StoreLimits::default());
let mut raised = None;
for round in 0..3_u64 {
    let at = Timestamp::from_unix_millis(round * 10_000);
    let samples = [Sample::new(&MEMORY_USED, 93.0, at)];
    store.ingest(&samples);
    let mut output = Output::new();
    observer.observe(&Update::new(at, &samples, &store), &mut output);
    raised = raised.or_else(|| output.findings().first().cloned());
}

let finding = raised.unwrap();
assert_eq!(finding.phase, Phase::Raised);
assert_eq!(finding.summary, "Memory usage is high: mem.used_percent is 93 (above 90)");
```

## Detectors

| Observer | Question it answers | Main knobs |
| --- | --- | --- |
| `ThresholdObserver` | Is the latest value, the increase since the last round or, for `onset`, a reading that just got worse, past a limit? | `comparison`, `warning`, `critical`, `signal` (`latest`, `delta` or `onset`), `labels` |
| `ForecastObserver` | At the current trend, when will the series reach a limit? The `robust` and `damped` estimators add a range that is labeled uncalibrated, and `history = "tiered"` reads the retention tiers of the store | `limit`, `warning_within`, `critical_within`, `min_r_squared`, `window`, `estimator`, `min_span`, `history`, `lookback` |
| `AnomalyObserver` | Is the newest value far from the median of recent history, measured in robust deviations? | `warning_z`, `critical_z`, `direction`, `min_scale`, `window` |
| `ShiftObserver` | Has the level moved and stayed moved? A CUSUM over the most recent points against an older baseline. | `baseline`, `recent`, `drift`, `warning_h`, `critical_h`, `direction` |
| `ModelObserver` | What does a small trained model say about a window of features? | the model's manifest: `window`, `features`, `thresholds` |

The forecast rules and the command `sysora predict` share one forecasting core, the `trend` module: `trend::forecast` turns a history and a `Target` into an `Answer` that is either a prediction with a range and a confidence label or a named refusal such as `insufficient_history`, `series_reset` or `gap_too_large`. The core fits a robust or a damped trend, removes a daily pattern when two days allow it, and is documented and measured in `docs/observers.md` and `docs/evaluation.md`.

The anomaly and shift detectors use the median and the median absolute deviation, so a few outliers in the baseline do not hide the next one. `min_scale` is the smallest deviation worth caring about, and it keeps a perfectly flat series from turning noise into an alarm.

## Rules and configuration

Rules are plain data and can be written in TOML. Sysora ships defaults for threshold, forecast and anomaly rules. A section can be switched off, individual default rules can be disabled by id, and a custom rule with the id of a default replaces it.

```toml
[observers.threshold]
disable = ["cpu.iowait"]

[[observers.threshold.rules]]
id = "custom.disk"
description = "Disk is busy"
metric = "disk.busy_percent"
domain = "storage"
comparison = "above"
warning = 80.0
critical = 95.0
raise_after = 6

[observers.incidents]
cooldown = "5m"
```

`ObserversConfig::pipeline` validates every rule, reports the id of the first invalid one, and builds the pipeline together with any loaded models.

## Pausing observers

`Pipeline::set_paused(prefix, paused)` stops or resumes every observer whose name starts with the prefix and returns how many it matched, and `Pipeline::paused` lists the ones that are paused. A paused observer is skipped in every round and does not publish. Each finding it had open is emitted once as `Cleared`, with a summary that ends in `observer paused`, so a finding never stays open on something that is no longer evaluated. A resumed observer is evaluated again from the next round. The agent uses it to stop the model observers (`model:` prefix) at the levels of the governor that do not run models.

## Replacing observers while running

A running pipeline can be rebuilt without losing the observers that must survive. `Pipeline::split_off(index)` moves the tail out, `Pipeline::take_prefix(prefix)` moves the observers whose name starts with the prefix out, and `Pipeline::append(other)` adds observers at the end. Both keep the state of the observers they move, including what they hold open. `Pipeline::release_all(at, why)` emits every open finding once as `Cleared` with a summary that ends in the reason, so a replaced observer never leaves a finding open. `IncidentTracker::reconfigure(config)` swaps the grouping settings and keeps the open incidents. The agent uses them to reload its configuration.

## Models

```rust,ignore
let loaded = ModelPack::open(dir)?.load(MemoryBudget::from_megabytes(100));
let pipeline = config.pipeline(loaded.loaded)?;
```

A model is evaluated only when every feature has a full window of points. Until then it publishes nothing, so a model never guesses from partial data. If the model returns an error the pipeline records a fault and keeps the other observers running.

Hysteresis counts rounds, not seconds. With the default ten second interval, `raise_after = 3` means thirty seconds.
