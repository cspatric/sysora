# Observers

An observer is anything that watches the series of a host and reports findings. The statistical detectors and the small models are the same kind of thing: they implement one trait, run in one pipeline, and report through the same findings, incidents and sinks. The decision and its trade-offs are in [ADR 0007](adr/0007-models-and-detectors-as-observers.md).

This page is for someone who wants to add a detector, ship a model, or understand what the agent does with them. For the keys that configure the built-in detectors, see [configuration.md](configuration.md).

## Where observers sit in a round

Each round the agent collects samples, stores them, and hands the round to the pipeline. The pipeline runs every observer in a fixed order: the threshold, forecast, anomaly and shift detectors, then the models in manifest order, then any observer added by a program that embeds the agent. The diagram of the whole round is in [architecture.md](architecture.md#the-agent-round).

## The Observer trait

```rust
pub trait Observer: Send {
    fn name(&self) -> &str;

    fn observe(&mut self, update: &Update<'_>, output: &mut Output);
}

pub struct Update<'a> {
    pub at: Timestamp,
    pub samples: &'a [Sample],
    pub store: &'a SeriesStore,
    pub max_age: Duration,
}
```

- `name` identifies the observer in the status file and in logs.
- `observe` runs once per round. The observer is `&mut self`, so it keeps its own state between rounds.
- `Update::at` is the time of the round. `Update::samples` are the samples collected in this round, including the agent's own vitals. `Update::store` is the whole bounded history, which already contains this round's samples. `Update::max_age` is how old the newest point of a series may be before it counts as stale. `Update::new` sets it to zero, which accepts only points of the current round, and the agent sets it to one and a half intervals.
- `Output` is where an observer writes. `output.finding(finding)` reports a finding. `output.sample(sample)` publishes a derived series, as a model does with its score. `output.fault(message)` reports that the observer could not do its work this round, without stopping it.

Samples that an observer writes to `Output` enter the store after the pipeline has run, so observers see them from the next round.

## Adding a detector

There are three ways, from the lightest to the heaviest.

### With a rule

If a threshold, forecast, anomaly or shift detector answers the question, add a rule to the configuration. No code is needed. See [Writing custom rules](configuration.md#writing-custom-rules).

### With an observer in an embedding program

A program that embeds the agent implements `Observer` and registers it with `AgentBuilder::observer`. The observer runs after the built-in ones, and is scheduled, isolated, reported in the status file and grouped into incidents like them. `crates/agent/examples/custom_observer.rs` is a complete program, and it runs with `cargo run -p sysora-agent --example custom_observer -- 80`. The observer in it, from that file:

```rust
impl Observer for MemoryCeiling {
    fn name(&self) -> &'static str {
        "memory-ceiling"
    }

    fn observe(&mut self, update: &Update<'_>, output: &mut Output) {
        let Some(sample) = update.samples.iter().find(|sample| sample.metric.name() == METRIC)
        else {
            return;
        };
        let above = sample.value > self.ceiling;
        match (above, self.exceeded) {
            (true, false) => output.finding(self.finding(update, sample.value, Phase::Raised)),
            (false, true) => output.finding(self.finding(update, sample.value, Phase::Cleared)),
            _ => {}
        }
        self.exceeded = above;
    }
}
```

and the registration:

```rust
let mut agent =
    Agent::builder(config).sink(Console).observer(MemoryCeiling::new(ceiling)).build()?;
```

### As a built-in detector

Add a module to `crates/observers` with the observer and a rule type. The rule type derives `Deserialize` with `deny_unknown_fields` and implements `Rule`, whose `validate` method refuses bad values. Add a section for it to `ObserversConfig` and push the observer in `ObserversConfig::pipeline`. A detector that watches many series should keep its state in an `Episodes`, which gives it the hysteresis described below.

An observer reports a state, not an event. A good observer emits `Raised` when a condition starts, `Updated` when its severity changes, and `Cleared` when it ends, and emits nothing in between. The pipeline remembers the open findings of each observer, which is how it can clear them if the observer is disabled.

## Findings and their lifecycle

A finding says that something about one series needs attention.

| Field | Meaning |
| --- | --- |
| `at` | Time of the round, in Unix milliseconds. |
| `observer` | Which observer produced it: `threshold`, `forecast`, `anomaly`, `shift`, `model` or a custom name. |
| `rule` | The rule id, or the model id for a model. |
| `domain` | `memory`, `cpu`, `storage`, `network`, `kernel`, `container`, `agent` or `other`. |
| `severity` | `info`, `warning` or `critical`. |
| `phase` | `raised`, `updated` or `cleared`. |
| `metric`, `labels` | The series the finding is about. |
| `summary` | One sentence for a person. |
| `evidence` | Numbers behind the finding, such as `value` and `threshold`, as a map from name to number. |
| `windows` | The window of each series that the verdict rests on, left out when there is none. Each entry names the series (`metric` and `labels`), the time of its first and last point (`from` and `to`, in Unix milliseconds) and the number of `points`. |

A threshold rule reads one point, or two for a delta. A forecast, anomaly or shift rule reads the whole window it fits or compares, and a model lists one window per input series, in the order of its features. A window never crosses an interruption of its series. When a counter reset or a clock step cut the series and older points were left out, the window has `bounded_by`, with the `at` and the `reason` of that interruption, so a reader can tell that the history before it was not used. A finding that closes because its series stopped reporting has no window, because nothing was evaluated. The windows say where the verdict came from. They do not say that the inputs were healthy, and a finding does not yet list an input whose collector was degraded or denied.

The identity of a finding is `observer/rule/series`, for example `threshold/storage.filesystem_full/fs.used_percent{device="/dev/vda1",fstype="ext4",mount="/"}`. One rule on a labeled metric keeps one finding per series.

```mermaid
stateDiagram-v2
  [*] --> Quiet
  Quiet --> Active: raised after raise_after rounds
  Active --> Active: updated when the severity changes
  Active --> Quiet: cleared after clear_after quiet rounds
  Active --> Quiet: cleared when the series stops reporting
```

### Hysteresis counts rounds

A condition has to hold for several rounds before a finding appears, and has to be gone for several rounds before it clears. This keeps one noisy round from raising and clearing an alert. The counts are in rounds, not seconds: with the default interval of 10 seconds, `raise_after = 3` means thirty seconds.

- **Raise.** The condition must hold for `raise_after` consecutive rounds. A quiet round resets the count.
- **Escalate.** A higher severity is reported at once, as `updated`.
- **Lower.** A lower severity must hold for `clear_after` consecutive rounds before it is reported, as `updated`.
- **Clear.** The condition must be absent for `clear_after` consecutive rounds. The `cleared` finding carries the severity that was last reported.
- **Vanish.** If the series stops reporting and leaves the store, its finding is cleared at once with the summary "stopped reporting".

An example with `raise_after = 3` and `clear_after = 3`:

| Round | Observed | Record |
| --- | --- | --- |
| 1 | warning | none, 1 of 3 |
| 2 | warning | none, 2 of 3 |
| 3 | warning | `raised`, warning |
| 4 | critical | `updated`, critical |
| 5 | warning | none, 1 of 3 |
| 6 | warning | none, 2 of 3 |
| 7 | warning | `updated`, warning |
| 8 | quiet | none, 1 of 3 |
| 9 | quiet | none, 2 of 3 |
| 10 | quiet | `cleared`, warning |

A model observer raises after 2 rounds and clears after 3 unless `models.raise_after` and `models.clear_after` say otherwise, and `models.cooldown` can make a cleared output wait before it raises again ([configuration](configuration.md#models)).

### Missing and short data

A quiet round and a round without data are different, and the detectors keep them apart. Each series a rule looks at ends in one of three outcomes.

| Outcome | When | Effect on the episode |
| --- | --- | --- |
| Evaluated | The newest point is no older than `max_age` (one and a half intervals in the agent), and there are enough points since the last interruption | Counts as observed or quiet, as above |
| Insufficient | The series has fewer points than the rule needs since it started or since its last interruption | The episode is held |
| Unavailable | The newest point is older than `max_age`, or the model failed | The episode is held |

A held episode is not raised, lowered or cleared, and its raise count is neither advanced nor reset. A stopped collector or a counter reset therefore cannot clear a real finding, and stale data cannot raise one. If the series never comes back it leaves the store after `store.stale_after` and the finding is cleared as "stopped reporting". A trend whose fit is too weak for a forecast counts as evaluated, because the observer did judge it. The model observer holds its episode the same way and publishes no score when a feature lacks a full window.

The pipeline sums the outcomes per observer, and `sysora status` shows them as `EVALUATED`, `INSUFFICIENT` and `UNAVAILABLE`.

## Exhaustion forecasts

A forecast rule estimates when a series reaches its `limit`. The rule chooses an estimator with `estimator`, and the default is the one of every earlier release, so a rule that says nothing behaves as before. `sysora predict` asks the same question of a recorded trace, with the same code, see [The forecasting core](#the-forecasting-core).

| Estimator | What it fits | What it answers besides the time | When it stays quiet |
| --- | --- | --- | --- |
| `least_squares` | A line through the newest `window` points by least squares | Nothing | The fit is below `min_r_squared`, or the line does not head for the limit |
| `robust` | The Theil–Sen line: the median of the slopes between all pairs of points, over at most 128 points, a longer window being thinned to the median of equal buckets | An earliest and a latest time, from the 80% range of that slope (the rank interval of Sen, widened for the lag-one autocorrelation of the residuals) and the uncertainty of the current level | The 80% range of the slope reaches zero or the wrong side of it, or the median slope does not head for the limit |
| `damped` | A damped trend (Holt), fitted by a search over its three parameters on at most 128 cells: a trend that slows down, so a series that levels off is not read as one that fills | The same range, and the level the series levels off at when it will not reach the limit | The series levels off short of the limit, or the range of the slope reaches zero |

A rule reads the newest `window` raw points of the store. With `history = "tiered"` it reads the last `lookback` from the retention tiers once the raw ring has dropped a point, as [Configuration](configuration.md#forecast-rules) describes and [ADR 0053](adr/0053-forecasts-read-the-retention-tiers-after-the-raw-ring-drops-a-point.md) decides. The shipped rules keep `least_squares` on raw points.

A forecast ends in one of five states, and the rule never turns a missing answer into a number.

| State | Meaning | What the rule does |
| --- | --- | --- |
| Insufficient | Fewer than `min_points` points, or a history shorter than `min_span`, since the series started or since its last interruption | Counts the series as insufficient and holds its episode, as in [Missing and short data](#missing-and-short-data) |
| Unavailable | The newest point is stale, the window holds one instant, or, for `robust`, a value is not finite | Counts the series as unavailable and holds its episode |
| Unclear | The data do not support a trend: the fit is below `min_r_squared`, or the range of the robust slope includes zero | Counts as evaluated and quiet |
| Receding | The trend is flat or moves away from the limit | Counts as evaluated and quiet |
| Approaching | The limit is reached in `seconds_remaining` | Raises or updates a finding when the time is within `warning_within` or `critical_within` |

A finding from the `robust` estimator has `earliest_seconds` and `latest_seconds` next to `seconds_remaining` in its evidence, and its summary ends with the range, as in `will reach 0 in about 3h 20m (range 2h 10m to 5h 40m, uncalibrated)`. The range is labeled uncalibrated because no measurement shows that it covers the real time at the rate its construction suggests, and so no probability is printed next to it. The severity is judged on `seconds_remaining`, not on the early edge of the range.

### What the experiment E5 shows on synthetic fixtures

The experiment E5 of the [research plan](research-plan.md#e5-exhaustion-forecasting) compares forecasts at lead times of 1, 6 and 24 hours before a resource is exhausted. `crates/observers/tests/exhaustion_e5.rs` runs it on traces that the test generates, with fixed seeds. Four families fill a resource: a line, a line with bursts of temporary files, a sawtooth of log rotation on a rising base, and steps of batch writes, 40 traces each, with a noise of 0.05% of the capacity (quiet) or 0.2% (noisy), autocorrelated at 0.9. Five families never fill it, 30 days each, two traces per family: flat, a daily swing of 8% of the capacity, a bounded rotation sawtooth, plateaus with bursts, and a bounded random walk. Each candidate forecasts the time to exhaustion at each lead. A forecast that gives no time counts as an error of 100%, and so does any error above 100%.

| Candidate | History it reads |
| --- | --- |
| v0.1 | `least_squares` on 30 minutes at 10 seconds, with the shipped storage rule: `min_points` 60, `min_r_squared` 0.9 |
| robust on the store | `robust` on one hour at 10 seconds, the raw ring of a series at the default of 360 points |
| robust on a tier | `robust` on 6 hours of one-minute means, which the test computes from the raw samples and which the one-minute [retention tier](configuration.md#storetiers) of the agent keeps |

Median relative error of the predicted time, and how many of the 160 cases per lead got a time:

| Noise | Candidate | 1 h lead | 6 h lead | 24 h lead |
| --- | --- | --- | --- | --- |
| Quiet | v0.1 | 9% (93) | 44% (94) | 44% (95) |
| Quiet | robust on the store | 4% (119) | 35% (117) | 31% (116) |
| Quiet | robust on a tier | 3% (148) | 1% (159) | 1% (158) |
| Noisy | v0.1 | 100% (3) | 100% (2) | 100% (1) |
| Noisy | robust on the store | 17% (118) | 37% (117) | 40% (110) |
| Noisy | robust on a tier | 11% (153) | 3% (158) | 2% (158) |

Coverage of the range, in percent of the cases that got one, at the 1, 6 and 24 hour leads: robust on the store 90, 60 and 59 (quiet) and 90, 61 and 57 (noisy), robust on a tier 100, 91 and 92 (quiet) and 100, 92 and 94 (noisy). The range is built to hold the truth 80% of the time, so a tier that covers 91% to 100% is wider than it needs to be, and the raw ring that covers 57% to 61% at the longer leads is narrower than it claims.

False alarm episodes per fixture host-month, averaged over the five families that never fill the resource, with an episode raised after two evaluations two minutes apart: 40, 39 and 30 for v0.1, robust on the store and robust on a tier at the quiet noise, and 95, 49 and 30 at the noisy one. In every case the bounded rotation sawtooth gives most of them, 134 or 135 per month for each candidate at the quiet noise, because a ramp that resets before the disk fills looks like a fill to any trend over six hours or less.

Read against the acceptance criterion of E5, and only on these fixtures:

- **Error.** Robust on a tier has at least 25% lower median error than v0.1 at every lead, at both noise levels. Robust on the store has it at the noisy level and not at the quiet one, where its error at the 6 hour lead is 22% lower. At the noisy level v0.1 answers 1 to 3 cases of 160, because its fit gate of 0.9 over 30 minutes of noisy data is rarely met, so that margin says more about the gate than about the estimator.
- **False alarms.** At least half fewer than v0.1 only for robust on a tier at the noisy level (30 against 95). At the quiet level it is 26% fewer.
- **Coverage.** No candidate covers between 75% and 85% of the cases at every lead: the tier is above it and the raw ring is below it at the 6 and 24 hour leads. The range keeps its label uncalibrated, whatever the fixture says for a single lead.
- **Where it fails.** The sawtooth and steps families remain the hard cases. On the sawtooth, robust on a tier has a median error of 26% to 100%, depending on the lead and the noise, and on steps the one-hour history of the store holds too few of them to give a time in most cases.

None of this is a measurement on a real host. The fixtures are written for this test, the noise level is an assumption that decides whether v0.1 answers at all, and no recorded trace and no public trace was used. The test computes the one-minute means itself, so it does not exercise the tier of the agent. The [forecast backtest](evaluation.md#forecast-backtest) runs the shipped code through the real store and the tiers, on synthetic series and on recordings. The default of every forecast rule stays `least_squares`. The damped trend is built and is measured in the backtest. The quantile network that E5 lists as a candidate was not built. To repeat the run, which takes about four minutes in release mode:

```sh
cargo test --release -p sysora-observers --test exhaustion_e5 -- --ignored --nocapture
```

A smaller run of the same code is part of the normal test suite and checks that the experiment is reproducible, that the criterion is applied as the plan states it, and that every candidate finds the exact time on a noise-free line.

## The forecasting core

The `trend` module of the `sysora-observers` crate is the one piece of code that answers "when does this series reach its limit, and how sure is that?". A forecast rule calls it to decide whether to raise a finding, and [`sysora predict`](cli.md#predict) calls it to print the answer for a recorded trace. Because both call the same functions, they agree on the same history, and a randomized test of 300 series compares the projection of a rule with the forecast of the core to one part in a billion. [ADR 0052](adr/0052-one-forecasting-core-serves-the-detectors-and-predict.md) records the decision.

### What it answers

The core returns one of nine answers and never a number it cannot back. Five come with a fit: `forecast`, `not_exhausting_within_horizon`, `no_trend`, `limit_reached` and `limit_unknown`. Four are refusals that carry the counts behind them: `insufficient_history`, `series_reset`, `gap_too_large` and `not_finite`. `sysora predict` adds a tenth, `series_missing`, for a pattern that matches no series. [The command reference](cli.md#the-states) describes each one.

A forecast that crosses the limit is `forecast`, with the median time to the limit, an earliest and a latest time, and a `reach` of `within` the horizon or `possible`, when the median is after the horizon but the earliest end of the range is inside it. A series whose slope cannot be told from zero is `no_trend`, and the value it has at the end of the horizon is its level, not a line through noise.

### How it fits

- **The window.** The history is cut at the last interruption of the series, a counter reset or a clock step, because what came before it is not the same quantity. It is cut again at a gap of more than six times the usual step, and a newest point that is older than that before the moment of the forecast is a gap too, so a series that stopped is not extrapolated. What remains needs at least `min_points` points, 30 by default and never fewer than 5, over at least `min_span`, 30 minutes by default.
- **The robust trend.** The line of Theil and Sen over at most 128 points. A longer window is first thinned to the median of equal buckets. The residuals, in the order of time, give the lag-one autocorrelation, which lowers the effective number of samples, and the 80% range of the slope is the rank interval of Sen widened for it.
- **The daily pattern.** With at least two full days of history, a profile of 24 hourly bins in UTC is estimated in two passes, with at least three points in each bin, and removed when it takes the noise of the residuals down to 70% or less of what it was. Without it, the swing of a daily cycle reads as a slope.
- **The time to the limit.** Its median is where the fitted line crosses the limit. Its range combines the two ends of the slope range with a margin of 1.28 standard deviations, the 80% level, for the uncertainty of the current level and the scatter of the observations, so it errs wide: on a clean straight line it holds the truth 95% of the time.
- **The damped trend.** A Holt trend with a damping factor, fitted by a search over its three parameters on at most 128 cells. It levels off by construction, so it answers `not_exhausting_within_horizon` with the level the series levels off at, and it is quiet on a series that saturates. `estimator = "damped"` and `--method damped` force it. `auto` uses it only when no daily pattern was removed and the two halves of the window show a clear slowdown: at least 16 points in each half, ranges of the two slopes that do not overlap, and a later slope under 70% of the earlier one. A series that speeds up by the same test, with a later slope above 140% of the earlier one, is flagged as accelerating.
- **The confidence label.** `high`, `medium` or `low`, from the weaker of two grades. One is the relative width of the range, its length over its median, which is high at 0.5 or less and medium at 1.5 or less. The other is the effective number of samples, high at 30 and medium at 12. Each reason then lowers the label by one step: the series is accelerating, the level of the newest values sits off the fitted line, or the median time is more than three times the span of history that was fitted. The label orders the quality of an estimate. It is not a probability, and the [backtest](evaluation.md#forecast-backtest) shows it ordering the error of the time but not the coverage of the range.

### Where the history comes from

The core reads a history of points and says where they came from. For a rule with `history = "raw"`, and for a rule that asks for no more than the raw ring holds, they are the newest raw points of the store. For a `tiered` rule, and for `sysora predict`, the choice is made by [ADR 0053](adr/0053-forecasts-read-the-retention-tiers-after-the-raw-ring-drops-a-point.md): the raw points while the ring has dropped none, which is the whole history; and, once it has dropped one and the lookback is longer than what it still holds, the finest tier that covers the lookback, the one minute tier up to 24 hours and the ten minute tier up to 7 days. The answer carries `resolution_seconds`, and a finding that was judged on a tier has it in its evidence. On a clean line the two readings of the same history agree on the time to the limit within 0.5%, measured at 0.03% over a day and 0.004% over a week.

### Bounds

| What | Bound |
| --- | --- |
| Points fitted | 128, after thinning. |
| History of a rule | `lookback` above 0 and at most 30 days. |
| History of `predict` | `--lookback` from 10 minutes to 7 days. |
| Horizon | At most 30 days, and `--horizon` from 1 minute. |
| Series read by `predict` | 256, and 4,320 raw samples each. |
| Window | `min_points` at least 5, `min_span` as the rule says. |

### What it does not do

- **It extrapolates a line.** A series that grows faster and faster is read as a line: on synthetic exponential growth the range holds the truth in none of 400 cases. A step inside the window is read as a slope when the step is followed by a climb. See [the backtest](evaluation.md#forecast-backtest) for the numbers.
- **It does not calibrate its range.** The range is built to hold the truth 80% of the time, is wider than that on clean lines and narrower on steps, cycles and growth, and carries no probability.
- **It does not use a model of the pack.** No Predictor exists, see [models.md](models.md#predictor).
- **It does not change a shipped rule.** The default rules keep `least_squares` on raw points, and which of them should read the tiers is to be decided on a recording that holds a real exhaustion, which the 27 hour recording of a real server does not.

## Incidents and cooldown

The `IncidentTracker` groups the findings of one domain into one incident, so a node that runs out of memory produces one incident and not one alert per symptom.

- An incident opens when a finding of at least `min_severity` is raised or updated in a domain that has none open. There is at most one open incident per domain.
- Findings of that domain join the incident as members. The incident's severity is the highest severity among its active members, and `peak_severity` is the highest it ever reached.
- It is `updated` when a member joins, changes severity or clears.
- It is `resolved` when every member is cleared and the domain has stayed quiet for `cooldown`. A finding that comes back before that joins the same incident, so a flapping condition does not open a new incident each time.
- A member counts its returns. `since` is when it first joined, `occurrences` is how many times it was raised, starting at 1, and `last_raised_at` is when it was raised last. A record from an agent that did not write them is read as one occurrence raised at `since`.
- Its id is the domain and the opening time, for example `storage-1760000000000`.

`observers.incidents` in the configuration sets `cooldown`, `min_severity` and `max_members`.

A condition that comes back on a schedule opens one incident for each time when its period is longer than `cooldown`. On a recorded host, a scheduled job pushed a container over its memory limit every ten minutes for 27 hours, and the agent opened and resolved 122 incidents of the memory domain and 122 of the container domain, each of them lasting three minutes. Set `cooldown` above the period, `"15m"` in that case, and the same condition stays one incident for as long as it keeps coming back. The member shows how many times it was raised, and the incident resolves after the first quiet stretch longer than the cooldown, such as the night.

## Records

The agent writes findings and incident changes as JSON lines. Each line has a `record` field, `finding`, `incident` or `shadow`, and a `resource` that says where it came from, so a log pipeline can route by cloud provider, node or pod. `at` is in Unix milliseconds. The values below are examples.

Every record also carries a header, flattened into the object, so that a consumer can detect gaps:

- `schema` is the record schema version, 2 at present. A record without it is read as schema 1. A field can be added without changing the number, so a reader ignores the fields it does not know, as `sysora-ml` does. The number changes when a field is removed or changes its meaning.
- `boot_id` is new for each agent run. It is built from the start time, the process id and a counter, and it is not a UUID.
- `seq` starts at 1 in each run and counts findings and incident events together. A jump means missing records, a drop to 1 with a new `boot_id` means a restart, and a repeated pair means a replay.

A `shadow` record has the fields of a `finding` and is written for a model in [shadow mode](#shadow-mode): the findings it would have raised, which no incident, alert or finding count includes. A reader that does not know the record fails on it instead of counting it as an alert, and `sysora-ml` ignores it unless it is asked to count it (`compare --shadow`).

The examples below leave the header out for width. A real line starts `{"record":"finding","schema":2,"boot_id":"19b2f0c8a40-3a7f-0","seq":41,`.

```json
{"record":"finding","resource":{"host.name":"node-1","service.name":"sysora-agent","service.version":"0.1.0-dev","virtualization":"virtual"},"at":1760000000000,"observer":"threshold","rule":"storage.filesystem_full","domain":"storage","severity":"critical","phase":"raised","metric":"fs.used_percent","labels":{"device":"/dev/vda1","fstype":"ext4","mount":"/"},"summary":"Filesystem is nearly full: fs.used_percent{device=\"/dev/vda1\",fstype=\"ext4\",mount=\"/\"} is 96.2 (above 95)","evidence":{"threshold":95.0,"value":96.2},"windows":[{"metric":"fs.used_percent","labels":{"device":"/dev/vda1","fstype":"ext4","mount":"/"},"from":1760000000000,"to":1760000000000,"points":1}]}
```

An incident record carries the whole incident with its members. `change` is `opened`, `updated` or `resolved`.

```json
{"record":"incident","resource":{"host.name":"node-1","service.name":"sysora-agent","service.version":"0.1.0-dev","virtualization":"virtual"},"change":"opened","incident":{"id":"storage-1760000000000","domain":"storage","severity":"critical","peak_severity":"critical","opened_at":1760000000000,"updated_at":1760000000000,"resolved_at":null,"members":[{"finding":"threshold/storage.filesystem_full/fs.used_percent{device=\"/dev/vda1\",fstype=\"ext4\",mount=\"/\"}","rule":"storage.filesystem_full","metric":"fs.used_percent","labels":{"device":"/dev/vda1","fstype":"ext4","mount":"/"},"severity":"critical","summary":"Filesystem is nearly full: fs.used_percent{device=\"/dev/vda1\",fstype=\"ext4\",mount=\"/\"} is 96.2 (above 95)","since":1760000000000,"cleared_at":null,"occurrences":1,"last_raised_at":1760000000000}]}}
```

The `resource` map holds `service.name`, `service.version` and `host.name`, and the keys that environment detection found: `cloud.provider`, `cloud.instance_id`, `orchestrator`, `container.runtime`, `virtualization`, `k8s.namespace` and `k8s.pod`.

## Fault isolation

One faulty observer must not take the agent down, and the host must keep being observed.

- The pipeline runs every observer inside a panic guard. A panic is caught, recorded as a fault with its message, counted in `agent.observer_faults_total` and logged as a warning. The round continues with the other observers.
- Three panics in a row disable the observer for the rest of the process. Its open findings are cleared with the summary `<rule>: observer disabled after repeated faults`, `agent.observers_disabled` counts it, and the status file shows it as `disabled`. A round in which the observer returns normally resets the count.
- A soft fault is `output.fault(message)`. It is recorded and counted like a panic but does not count towards the three, and the observer keeps running. A model that returns an error uses it.
- A default rule on each of these counters raises an `agent` finding, so a faulty observer is visible in the same records as everything else.

What is not isolated: an observer that never returns blocks the single loop. A slow observer lengthens the round, which `agent.tick_duration_seconds` shows and the default rule `agent.slow_rounds` watches, and one that never returns stops the status file from being updated, so `sysora health` starts to fail. Isolation also depends on panics unwinding, so a build with `panic = "abort"` would lose it.

## The model pack

A model reaches the agent only through a **model pack**: a directory with a `manifest.toml` and one `.safetensors` file per model. The agent opens the pack in `models.dir`, checks every model against its SHA-256 digest, loads those that fit in `models.memory_budget_mb`, and adds one observer per loaded model. The format, from [crates/models/README.md](../crates/models/README.md#pack-format):

```toml
schema = 1
name = "sysora-nano"
version = "0.1.0"

[[model]]
id = "nano-memory"
tier = "nano"
domain = "memory"
file = "nano-memory.safetensors"
sha256 = "<64 hex characters>"
architecture = "mlp"
activations = ["relu", "relu", "sigmoid"]
license = "Apache-2.0"
thresholds = { warning = 0.7, critical = 0.9 }

[model.input]
window = 12
interval_ms = 10000

[[model.input.features]]
series = "mem.used_percent"
mean = 55.0
std = 20.0

[[model.input.features]]
series = "pressure.some_avg10"
labels = { resource = "memory" }
mean = 1.0
std = 3.0
```

- The weight file is a `safetensors` file with `f32` tensors `layers.{i}.weight` of shape `[outputs, inputs]` and `layers.{i}.bias` of shape `[outputs]`, one pair per entry in `activations`. This is the layout of `torch.nn.Linear`, so a trained network exports directly.
- The network input is the features in the order listed, each contributing its `window` most recent values from oldest to newest, normalized as `(value - mean) / std` and clipped to plus or minus 10. The input length must equal `window * features`.
- The network output is a single risk score in `[0, 1]`. `thresholds` turn it into warning and critical findings.
- `interval_ms` is optional. It is the time between two readings in milliseconds, which is the interval at which the model was trained. When it is set, the agent rejects the model unless `agent.interval` is the same number of milliseconds, and in a replay the interval is the one of the trace. A model without it loads at any interval. `sysora-ml train` always writes it, from the traces. An agent that does not know the key ignores it, as it does for any unknown key.
- `file` must be a plain file name. A manifest naming a path, a parent directory or an absolute path is rejected.
- Unknown keys are ignored so that newer packs still open on older agents. Unknown architectures are rejected per model, not per pack.

The manifest adds a few details that the format leaves implicit:

- `tier` is `nano`, `predictor`, `embedding` or `verifier`. `domain` is free text. `memory`, `cpu`, `storage` (also `disk` and `filesystem`), `network`, `kernel`, `container` (also `cgroup`) and `agent` map to the domains of findings, and anything else is `other`. `source` is an optional string.
- A feature names a series exactly: the metric name and the complete set of labels. `series = "pressure.some_avg10"` with `labels = { resource = "memory" }` is one series, and without the labels it would match nothing.
- Thresholds must satisfy `0 < warning <= critical <= 1`. The score is compared with `>=`.
- `mean` and `std` must be finite, and `std` above 0.
- Models load in manifest order, so list the most important first. Megabytes in the budget are MiB, and the budget counts the loaded network, not the buffers that one prediction allocates.
- A schema 1 pack has only `architecture = "mlp"`. The activations are `relu`, `tanh`, `sigmoid` and `identity`. A schema 1 network must produce exactly one output.

### What gets rejected

A directory without a `manifest.toml` is not a pack. The agent logs that at info level and runs without models, `sysora models list` says there is no pack and succeeds, and `sysora doctor` reports it as information. A problem in the manifest rejects the whole pack: a manifest that cannot be read, a TOML error, a `schema` other than 1 or 2, an empty or duplicate model id, a `file` that is not a plain file name, a malformed digest, an invalid input specification, which includes an `interval_ms` of zero, or thresholds out of range. Anything else rejects only the model concerned, with a reason, and the other models still load.

| Reason for rejecting one model | Meaning |
| --- | --- |
| the weight file is missing | The file named by `file` is not in the directory. |
| the weight file cannot be read | An I/O error other than not found. |
| the digest does not match | The SHA-256 of the file differs from `sha256`. Checked before any weight is parsed. |
| architecture is not supported | `architecture` is not one this build knows (`mlp`, `gru`, `tcn`, `autoencoder`). |
| the weights are invalid | The file is not valid safetensors, a tensor is missing, has another dtype than `f32` or has the wrong shape, a weight or bias is not finite, a layer has a dimension of zero or does not take as many inputs as the previous layer produces, the file holds more layers than `activations`, or the manifest lists no activations. |
| the network takes N inputs but the manifest describes M | The first layer does not match `window * features`. |
| the network produces N outputs | A score needs exactly one. |
| it was trained on readings N ms apart but the agent samples every M ms | `interval_ms` is not `agent.interval`. A window of readings taken at another pace is a different input, so the model is refused and the statistical observers carry on. |
| it needs N bytes but only M remain in the memory budget | The model does not fit. N is the size of the file when it is refused before it is read, which happens when it exceeds what remains by more than 64 KiB, and the size of the loaded network otherwise. |

In every case the agent keeps running on its statistical observers. A model that the loader refuses shows in `sysora models list`, `sysora models verify`, the status file and `agent.models_rejected`, and the `agent.models_rejected` default rule raises a finding for it. A pack whose manifest is invalid loads nothing and counts nothing, so that rule stays quiet. It is `invalid` in the status file, which `sysora status` prints as `invalid pack at <dir>: <error>`. It is also a failure in `sysora doctor`, an exit 1 from `sysora models list` and `sysora models verify`, and a warning in the log.

The format, the loader, the verification and the observer are implemented and tested with synthetic weights. The first trained pack, `sysora-trained`, three Nano models with Lab evidence only, ships with the npm packages, the release tarballs and the container image from `0.1.0-alpha.3` ([its card](../models/sysora-trained/README.md)). The agent reads `models.dir`, and when that is left at its default and does not exist, `share/sysora/models` under the prefix of its executable ([ADR 0021](adr/0021-model-pack-next-to-the-binary.md)).

## The `model.score` series

A loaded model becomes a `ModelObserver`. Each round it gathers the points that its features need, as [features.md](features.md) defines them. If a required feature does not have them, it does nothing: it never guesses from partial data, and an optional feature is replaced by zeros with a mask that says so. Otherwise it normalizes them, runs the network, calibrates each output, and publishes the result.

- The score is the series `model.score`, a gauge with unit `ratio` and the label `model` set to the model id (and `output` for a schema 2 model, which publishes one per output). It is clamped to `[0, 1]`. A network that fails or produces a value that is not finite produces a soft fault and no score.
- The score is compared with the manifest's `thresholds`: at or above `critical` is critical, at or above `warning` is a warning. It then goes through hysteresis, raise after 2 rounds and clear after 3 by default, like any other series. With `models.calibration = "host"` it must also be above a limit learned on this host, see [Calibrating a model per host](#calibrating-a-model-per-host).
- The finding has `observer` set to `model`, `rule` set to the model id, and the subject `model.score{model="<id>"}`. Its evidence holds `score`, `warning` and `critical`, and its windows name the points of each input series that the network read. In the status file the observer is named `model:<id>`.
- The score is a series like any other, kept in the store. A threshold, forecast, anomaly or shift rule can watch it, as in [Watching a model score](configuration.md#watching-a-model-score).

### Calibrating a model per host

The thresholds of a pack come from the calibration on Lab machines, and the scores of a real host are distributed differently. `models.calibration = "host"` adds a second condition, learned on the host. It is off by default, and with `"pack"` nothing changes: a test runs 400 scores through an observer built as before and one built with the default policy and compares every finding.

1. **Warm-up.** For `models.warmup`, each output feeds its calibrated score into four [quantile sketches](../crates/event-engine/README.md#statistics), one per quarter of the warm-up. Warm-up time counts only the time between scored rounds, and a gap is capped at six intervals (at least a minute), so downtime and a paused model do not finish it. Findings are held back, never silently: the status says `warming` with the progress, and counts what was held back.
2. **Learning.** When the time is up, the learned value of an output is the **lowest** of the quarter quantiles at `host_quantile`, each raised by the 1% error of the sketch and capped at the exact maximum of its quarter, and only quarters with at least 5 readings and a guaranteed quantile count. At least two quarters must qualify, or one when the warm-up has run twice as long. Then the sketches are dropped and the value is **frozen**.
3. **Judging.** A finding needs the score at or above the pack threshold of its severity and **above** the learned value times `host_margin`. The summary says `host limit 0.923` and the evidence holds `host_limit`. If that limit is 1 or more, the output cannot alert and the status says so.

Why the lowest quarter, and why frozen, is in [ADR 0074](adr/0074-an-incident-in-the-warm-up-is-not-learned-and-the-baseline-is-frozen.md). In short: an incident that fills only one or two quarters cannot raise the limit, and a baseline that kept learning would teach itself that a sustained incident is normal. The price is that a real change of regime is never absorbed, and an incident that fills every quarter is learned as normal. The [replay study](evaluation.md#replaying-recordings-with-host-calibration) shows both.

The state is keyed by the digest of the model file and the output name, so a new model starts warming again. `sysora status` shows, for each output, the learned quantile next to the pack warning threshold, the effective limits, and how many readings were held back, which is why a finding did or did not fire. [ADR 0073](adr/0073-per-host-calibration-of-model-alerts-is-opt-in.md) records the decision to make it opt-in.

### Schema 2 packs

A pack with `schema = 2` describes more than a pack of perceptrons. Agents that read only schema 1 refuse it as a whole, which is the point of the number. A schema 1 pack loads as before, unchanged, in the same build; the shipped `sysora-trained` pack is one and a test loads it from this build ([ADR 0037](adr/0037-feature-spec-pack-v2-and-shadow-mode.md)).

```toml
schema = 2
name = "demo"
version = "0.2.0"
card = "MODEL_CARD.md"

[[model]]
id = "gru-memory"
tier = "predictor"
domain = "memory"
file = "gru-memory.safetensors"
sha256 = "<64 hex characters>"
architecture = "gru"
precision = "f32"
activations = ["sigmoid"]
license = "Apache-2.0"
mode = "shadow"
version = "2"
card = "MODEL_CARD.md"

[model.input]
spec = "sysora.features"
spec_version = 1
interval_ms = 10000

[[model.input.features]]
kind = "window"
series = "mem.used_percent"
window = 12
mean = 55.0
std = 20.0

[[model.outputs]]
name = "pressure"
thresholds = { warning = 0.7, critical = 0.9 }
calibration = { kind = "logistic", center = 0.4, scale = 0.1 }
```

- A schema 2 manifest is strict: an unknown key is an error, where a schema 1 reader ignores it. `[model.input]` names the feature specification by `spec` and `spec_version`, and this build implements `sysora.features` version 1, described in [features.md](features.md). The features are a list of definitions, not a window by series, so a model can read differences, summary statistics and the time of day.
- `architecture` is `mlp`, `gru`, `tcn` or `autoencoder`, and `precision` is `f32` (the default) or `f16`. The tensor names, shapes and the reading of the input of each architecture are in [crates/models/README.md](../crates/models/README.md#architectures). A recurrent or convolutional network reads the features as channels by steps, so every feature must be a window or a delta of one length and none may be optional, or the model is rejected with a reason.
- `[[model.outputs]]` names each output of the network, in order, and the network must produce exactly that many. An output may have `thresholds`; one without never raises a finding but is still published as a score. `calibration` maps the raw output to a score in `[0, 1]`: `identity` (clamped), `logistic` with a `center` and a positive `scale`, or `percentile` with a table of at least 2 and at most 1025 raw values at evenly spaced ranks, which `sysora-ml` fits from the scores of a host. An autoencoder produces the mean squared reconstruction error, which has no scale of its own, so it needs a calibration to be thresholded.
- `version` and `card` are descriptive. `card` is a plain file name. Nothing reads the card at run time.
- The reasons for rejecting one model are those of schema 1 plus: the network produces N outputs but the manifest names M, and the features do not form the channel by step layout the network reads. A bad file for the `precision` is a weights error.

### Shadow mode

A model with `mode = "shadow"` runs and is scored every round, and cannot alert. Its findings are written as `shadow` records, not `finding` records, and they take no part in incidents or in the counts of findings. Its `model.score` series carries the label `mode="shadow"` next to `model`, and `output` for a schema 2 model. `sysora models list` shows the mode and the version, and `sysora doctor` names each shadow model.

The scores are not recorded round by round as records: the recorded trace replays to the same scores, and the `shadow` records say when the model would have alerted. `sysora-ml compare --run TRACE TIMELINE RECORDS --shadow` scores the records as they ran against the same records with the findings of the shadow models counted, on the same runs, with the paired intervals of [evaluation](evaluation.md). That is the evidence for promoting a model by changing its `mode`. There is no setting that overrides the mode of a model, so promotion is a new pack.

## How a model is trained and exported

A model reaches a pack in these steps. The `sysora-ml` package builds steps 2 to 6 for a small perceptron, with the limits listed in [training](training.md#what-the-pipeline-does-not-show). The `sysora-trained` pack was made this way.

1. **Frame the question.** One model, one domain, one score in `[0, 1]` for a question such as "is memory behavior abnormal?".
2. **Collect labeled windows.** Record runs with the [recorder](recording.md) while a fault is injected, or on a host that has real incidents. `sysora-ml train` replays each trace through the window rules of the agent and labels every window by one of two [rules](training.md#labels): a level that a series reaches within a horizon, or the fault timeline of the run. The Lab exists as two scripts that inject four faults ([making a run](evaluation.md#making-a-run)). The isolated Lab and curated datasets are planned for v0.2 in the [roadmap](roadmap.md), and do not exist yet.
3. **Choose features and normalization.** The series and labels are the `--feature` flags and the `window` is `--window`. The `mean` and `std` of each feature are computed on the training runs only, and the agent clips the normalized value to ±10, as the trainer does.
4. **Train a small network.** A multilayer perceptron with relu or tanh hidden layers, ending in a single output with a sigmoid, trained with numpy on whole runs held out for validation and test. Nothing else is needed to train it, and numpy is an optional extra.
5. **Compare with the baselines.** The report scores the model on the held-out runs next to two baselines that need no training, the last value and the trend, and warns when the model does not beat the better of them. That is the condition in [ADR 0006](adr/0006-ship-small-models-with-the-install.md) and the research question in [vision.md](vision.md). Beating the baselines on the data of one host is not the same as beating the statistical observers of the agent on a fleet, and the [report](training.md#the-report) says what it cannot show.
6. **Export and verify.** The trainer writes the tensors in the layout above, builds the manifest with its digests and checks the pack. The `sysora-ml` package serializes `f32` safetensors deterministically, holds a reference perceptron, builds and verifies packs, and has a contract test that makes the Rust loader and the Python side agree on the same bytes, within `1e-5`. That test covers a fixed pack and not each pack that is trained.

The Python side is a tool for packs and for this training. The pack tooling has no runtime dependency, and training adds numpy. The repository holds no dataset, and its only trained weights are the pack in `models/sysora-trained`, and `ml/` is the only place where Python is used. `python -m sysora_ml verify <pack>` and `sysora models verify` check the same digests from the two sides.

Installing a pack is described in [deployment.md](deployment.md#installing-a-model-pack).
