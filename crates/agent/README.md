# sysora-agent

The Sysora agent as a library. It wires the collectors, the observers and the small models into one loop, groups findings into incidents, and writes records to sinks. The `sysora` binary is a thin shell around it, and the same `Agent` can be embedded in your own program.

```text
collectors ──▶ samples ──▶ SeriesStore ──▶ Pipeline ──▶ findings ──▶ IncidentTracker
(procfs, cgroup v2)            ▲           statistical detectors             │
                               │           and small models                  ▼
                  the agent's own vitals                          records ──▶ sinks
                                                                        └──▶ status file
```

```rust
use sysora_agent::{Agent, Config, MemorySink, ModelsConfig, StatusConfig};
use sysora_telemetry::Timestamp;

let config = Config {
    models: ModelsConfig { enabled: false, ..ModelsConfig::default() },
    status: StatusConfig { enabled: false, ..StatusConfig::default() },
    sinks: Vec::new(),
    ..Config::default()
};

let sink = MemorySink::new();
let mut agent = Agent::builder(config).sink(sink.clone()).build()?;

let report = agent.tick(Timestamp::now());
assert!(report.samples > 0);
assert_eq!(agent.ticks(), 1);
# Ok::<(), sysora_agent::AgentError>(())
```

## One round

`Agent::tick` is the whole pipeline for one instant, and `Agent::run` calls it on a fixed cadence until a `Shutdown` is requested.

1. The collectors that are due read the host, and the agent adds its own vitals (see below). A source that waits for its period, or that the governor paused, does not run.
2. The samples go into the `SeriesStore`, a bounded set of ring buffers, grouped by the owner that produced them.
3. Every observer in the `Pipeline` looks at the round: thresholds, forecasts, anomaly and shift detectors, and every model that was installed with the agent. A model is one more observer, not a separate system.
4. Findings are grouped into incidents per domain.
5. Findings and incident changes become records, are redacted, and are queued for every sink, tagged with the resource the agent runs on. Each sink has its own bounded queue and its own thread.
6. The governor reads what the round cost the agent, and moves it to another level when a budget says so.
7. The status file is rewritten and stale series are evicted.

The agent times each stage (collect, store, evaluate, deliver and status) with the thread CPU clock, and publishes the numbers as series.

`run` keeps a deadline schedule, so a slow round does not shift the cadence. A round that overruns the interval skips the missed rounds instead of bursting. It returns `Exit::Signal` when a `Shutdown` was requested, and `Exit::Governor` when the governor asked the agent to stop because its memory stayed over the hard cap at the safe level, with the reason in the status file.

Nothing in a round can stop the agent. A collector that fails is isolated and backs off, an observer that panics is disabled after three faults in a row, a sink that fails or never answers is counted and skipped, and a status file that cannot be written is logged once. The agent reports each of these on itself.

## Governor and schedules

Every collector has a cost class, and every source runs every `n` rounds, between a floor and a ceiling. The governor measures the agent itself and moves it between four levels:

| Level | Sources | Models |
| --- | --- | --- |
| `Normal` | as configured | run |
| `Conserve` | C2 and C3 slower | run |
| `Minimal` | C2 and C3 paused, C1 slower | stopped |
| `Safe` | only C0 runs | stopped |

`Agent::level` and `Agent::governor` expose the state, `Level::allows_tools` and `Level::allows_investigations` say what the rest of the agent may start, and `Agent::request_collection` makes one source run in the next round whatever its period. Every change is a log line, a finding of the observer `governor`, a move of the series `agent.governor_level` and an entry of the status file, and a paused source is reported as paused by the governor, never as a source that measured nothing. The rules, the thresholds and the defaults are in [Resource budgets](../../docs/budgets.md#the-governor), and the keys in [Configuration](../../docs/configuration.md#budget).

## Bounded flow

The records of a round go to a bounded queue for each sink, `flow.sink_queue_records` long, that a thread of the sink drains. A full queue drops the oldest record, or the new one with `flow.drop = "newest"`, and counts the drop in `agent.sink_dropped_total`. A round waits at most `flow.settle` for the sinks that were idle, and never for a sink that is busy, so a sink that stops answering cannot stall the rounds. `Agent::stop` waits at most `flow.flush_timeout` for the queues to drain and counts the records of a sink that did not finish as abandoned.

## History tiers and baselines

`[store.tiers]` keeps 1 minute buckets for 24 hours and 10 minute buckets for 7 days for a short list of metrics, with a minimum, a maximum, a sum and a count in each bucket. At most 64 series are tiered, which takes at most 4.78 MiB. The governor suspends the tiers at the Minimal and Safe levels. `[store.baselines]` saves the tiers to a file that carries its schema and a SHA-256, atomically and without ever saving while the tiers are suspended, and loads it at start. A file that is missing, damaged or written for another schema or layout is ignored with the reason in the `history` section of the status file. `[store] owner_quota` caps the series of one source. `sysora_agent::bounds` lists every queue, buffer and cap with its limit and what happens when it is full, and a test keeps it equal to the table in `docs/budgets.md`.

## Privacy and sampling

Every record passes through `sysora-redact` before a sink sees it. The agent masks secrets in the summary and the label values of findings, in the member summaries and labels of incidents and in the resource values, and the incidents of the status file are masked the same way. `[privacy]` controls it, see [Configuration](../../docs/configuration.md#privacy). A record that holds nothing to mask is passed on unchanged.

The status file has a `privacy` block with the two switches, the number of records that were changed and the count of masks by kind, never the masked text, and a `sampling` block with the per source counters. With `[sampling]` enabled, each observer is a source with a budget of findings per window, and findings over the budget are dropped and counted. Incident records are never sampled. `Agent::sampling()` returns the shared board, so a source that reads a high volume stream can call `offer` with its own name and its counters appear in the same block. No built-in collector produces an event stream, so with the stock agent the only source is the observers.

The agent has no network sink. The egress policy of `[privacy]` is for the components that will send data off the host, and `PrivacySettings::egress` builds it.

## Recording and replay

With `recorder.enabled`, the agent writes the samples and series interruptions of each round to a trace before it analyses them. `sysora_agent::replay` runs a fresh agent over a trace, under any configuration, with no collector, and hands the records to a sink. The configured sinks, the status file and the recorder are switched off. The agent still detects its environment, which does not change the records, and loads the model pack from `models.dir`. The same trace, configuration and model pack give the same records, byte for byte. See [Recording and replay](../../docs/recording.md).

## Records

Records are one JSON object per line. `record` says what it is, and `resource` identifies where it came from, so a log pipeline can route by cloud provider, node or pod without parsing anything else. `schema`, `boot_id` and `seq` form a header that lets a consumer detect gaps and restarts, see [Records](../../docs/observers.md#records).

```json
{"record":"finding","schema":2,"boot_id":"19b2f0c8a40-3a7f-0","seq":41,"resource":{"cloud.provider":"aws","host.name":"ip-10-0-3-17","k8s.namespace":"sysora","k8s.pod":"sysora-agent-x7k2p","service.name":"sysora-agent","service.version":"0.1.0-dev"},"at":1760000000000,"observer":"threshold","rule":"memory.high_usage","domain":"memory","severity":"warning","phase":"raised","metric":"mem.used_percent","labels":{},"summary":"Memory usage is high: mem.used_percent is 93 (above 90)","evidence":{"threshold":90.0,"value":93.0},"windows":[{"metric":"mem.used_percent","labels":{},"from":1760000000000,"to":1760000000000,"points":1}]}
```

An incident record carries the whole incident with every member finding, and `change` is `opened`, `updated` or `resolved`.

Sinks implement `Sink`. The built in ones write JSON lines to stdout or to a size rotated file, and `MemorySink` collects records for tests. Delivery is best effort per sink: a failing sink loses the batch that failed and is retried with the next one, and `agent.sink_errors_total` counts the loss. A sink is called from a thread of its own, so it needs no locking of its own, and one that panics is counted as a failed batch.

## Vitals

Each round the agent publishes what it knows about itself as ordinary series, so the same observers can watch it.

| Metric | Meaning |
| --- | --- |
| `agent.tick_duration_seconds` | how long the previous round took |
| `agent.collector_errors` | collectors that failed with an error in the previous round |
| `agent.series` | series held in the store |
| `agent.samples_rejected_total` | samples the store refused: not finite, out of order or over the series limit |
| `agent.sink_errors_total` | failed deliveries to sinks |
| `agent.observer_faults_total` | observer panics and model errors |
| `agent.observers_disabled` | observers switched off after repeated faults |
| `agent.open_incidents` | incidents currently open |
| `agent.models_loaded`, `agent.models_rejected` | models of the installed pack that run and that were refused |

The collectors add the process level numbers `agent.memory_rss_bytes`, `agent.cpu_percent`, `agent.open_files` and `agent.threads`. The default rules raise findings in the `agent` domain when these leave their budgets. `sysora_agent::metric::catalog()` lists the vitals above, and the series of the governor, the stages, the sinks, the models and the caps, with their labels, are in [Observability](../../docs/observability.md#governor-and-budgets).

## Models

The agent opens the pack in `models.dir`, verifies every digest, loads what fits in `models.memory_budget_mb` and adds one observer per model. It never fails because of models: a disabled setting, a missing directory, an unreadable manifest, a tampered file or a model over budget each leave the agent running on the statistical observers, and the outcome is visible as `ModelsStatus` and in the status file.

With `models.calibration = "host"` each model learns a limit for its own score during `models.warmup`, keeps it in `models.state` (written atomically, ignored when the model file or the settings change) and reports it in the `calibration` section of the status file. The default, `"pack"`, writes nothing and runs as before. See [Calibrating a model per host](../../docs/observers.md#calibrating-a-model-per-host).

## Extending the agent

`AgentBuilder::sink` and `AgentBuilder::observer` add your own sinks and observers next to the built-in ones. A custom observer is scheduled, isolated and reported like any other: it shows up in the status file, its findings open incidents, and three panics in a row disable it without stopping the agent.

`AgentBuilder::outbound` installs an `Outbound`, an optional hook that the agent calls once per round to ask whether a status report is due (`status_due`, then `status` with the same report as `sysora status --json`) and with each case file an investigation finished (`case_file`, after the file was written to disk). Every method has an empty default and the agent does nothing for a hook that is not installed, so a build without one has no extra thread, memory or dependency. A hook must only enqueue: it runs inside the round. `sysora-uplink` implements it to send the two documents to a Hub, see [ADR 0063](../../docs/adr/0063-the-agent-sends-status-and-case-files-through-an-outbound-hook.md). The `[hub]` keys `send_status`, `status_period` and `send_cases` are in the [configuration](../../docs/configuration.md#hub).

`examples/custom_observer.rs` is a complete program with an observer and a sink. It runs three rounds against the host it is started on:

```console
$ cargo run -p sysora-agent --example custom_observer -- 80
```

## Status file

When `status.enabled` is set, the agent rewrites `status.path` after every round, atomically, with a JSON `StatusReport`: version, state, the process id (`pid`), collector health, observer statistics, models, sinks, store counters and the open incidents. It also carries the `governor` section (level, reason, budgets, the last window, the measurements that are missing), the `schedule` of every source with its class, multiple and pause, the `flow` of every sink, the time of every `stages`, the `caps` with their limits and hits, and `stopped_reason` when the governor stopped the agent. Every one of them is optional, so a file from an earlier version still loads. `StatusReport::liveness` calls the agent stale when the file is older than three intervals, and a stopped agent writes `running: false`. This is what `sysora health` reads, so it works as a container or Kubernetes probe without opening a port. `pid` is optional, so a file from an earlier version still loads, and `sysora agent start` and `sysora stop` use it to find the agent.

## Configuration

`Config` is plain data and deserializes from TOML. Every section and every key is optional, unknown keys are rejected, and `Config::validate` runs before anything starts.

```rust
use sysora_agent::{Config, SinkConfig};

let config = Config::from_toml(
    r#"
[agent]
interval = "15s"

[paths]
root = "/host"
sys = "/host/sys"

[collectors.filesystem]
mounts_file = "1/mounts"

[observers.threshold]
disable = ["cpu.iowait"]

[observers.incidents]
cooldown = "5m"

[models]
memory_budget_mb = 64

[[sinks]]
kind = "stdout"

[[sinks]]
kind = "file"
path = "/var/log/sysora/records.jsonl"
max_bytes = 33554432
keep = 5

[logging]
level = "info"
format = "json"
"#,
)?;

assert_eq!(config.sinks.len(), 2);
assert!(matches!(config.sinks[0], SinkConfig::Stdout {}));
# Ok::<(), sysora_agent::ConfigError>(())
```

| Section | What it controls |
| --- | --- |
| `agent` | the interval between rounds, at least one second |
| `paths` | where `/proc` and `/sys` are mounted, for containers that observe their node |
| `store` | history kept per series, the series limit and when idle series are dropped |
| `collectors` | which collectors run and their filters |
| `observers` | detector sections, default rules, custom rules and incident grouping |
| `models` | whether to load the installed pack, where it lives and the memory budget |
| `sinks` | where records go: `stdout` or `file` with rotation |
| `status` | the status file and whether it is written |
| `logging` | the level and the format (`text` or `json`) of the agent's own logs on stderr |
| `schedule` | the cadence of each cost class and the overrides of single collectors |
| `budget` | the CPU, memory, round and queue budgets and the thresholds of the governor |
| `flow` | the length and the drop policy of the sink queues, and the waits of delivery |

## Cloud and containers

The agent is meant to run as a `DaemonSet` or as a service on a virtual machine.

- `Environment::detect` finds the cloud provider, the orchestrator, the container runtime and the pod identity from files and environment variables only. It never calls a metadata service, so nothing leaves the host.
- Records go to stdout and logs go to stderr, which is what every container platform collects.
- With `hostPID`, a mount of the node's `/sys` and `/`, and `paths.sys`, `paths.root` and `collectors.filesystem.mounts_file` pointed at them, one pod observes its whole node. Keep `paths.proc` as `/proc` with `hostPID: true`.
- Memory is bounded by the store limits, the sink queues and the model budget, and the governor holds the agent to its budget. The agent needs no privileges beyond read access to those files.

## Embedding

```rust,ignore
let shutdown = Shutdown::listen()?;
let path = "/etc/sysora/sysora.toml";
let mut agent = Agent::builder(Config::load(path)?)
    .reloader(move || Config::load(path).map_err(|error| error.to_string()))
    .sink(MyForwarder::new())
    .build()?;
agent.run(&shutdown);
```

`Shutdown::listen` turns `SIGINT` and `SIGTERM` into a graceful stop and `SIGHUP` into a reload request. `Shutdown::new` gives a handle you can trigger yourself with `request` and `request_reload`. `Shutdown::wait_event` returns a `Wake`: `Stop`, `Reload` or `Timeout`. A stop wins over a reload, and several reload requests that arrive before the agent serves one count as one.

## Reloading the configuration

`SIGHUP` makes `Agent::run` call the function given to `AgentBuilder::reloader`, which returns a new `Config` or the reason it could not. An embedder can also call `Agent::reload(config, at)` or `Agent::reload_from_source(at)` itself. An agent built without a reloader rejects the request with that reason.

A reload either applies or is rejected as a whole. The new configuration is validated, the new observers, the model pack and the sinks are built next to the running ones, and only then does the agent swap them. A configuration that does not validate, a pack that is not usable, a model that no longer verifies or a sink that cannot be opened leaves the agent running on the previous configuration. The rejection is counted in `agent.reload_failures_total`, kept in the `reload` section of the status file, and raised as the finding `agent.reload_failed`, which is cleared by the next reload that is not rejected.

| Section | Applied by a reload |
| --- | --- |
| `schedule` | Yes. The planner is rebuilt and planned again for the current governor level. |
| `budget` | Yes. The governor takes the new limits and starts a new window. |
| `flow`, `sinks` | Yes. The sinks from the file get new queues and workers. Sinks added by `AgentBuilder::sink` keep theirs. |
| `observers` | Yes. The statistical observers are rebuilt, so what they held open is cleared once with the reason and they learn again. Observers added by `AgentBuilder::observer` keep their state. |
| `models` | Yes. The pack is read and verified again at every reload, even when the section did not change. Only the model observers are replaced when the pack alone changed. |
| `agent`, `paths`, `store`, `collectors`, `status`, `recorder`, `logging` | No. The reload names them in `restart_required` and the running values stay. |

`RELOADABLE_SECTIONS` and `RESTART_SECTIONS` list the two groups, and a test checks that every section of the configuration is in exactly one of them. The counters of the observers and sinks that are replaced are carried over, so `agent.observer_faults_total`, `agent.sink_errors_total`, `agent.sink_dropped_total` and `agent.model_inferences_total` never go back. A reload is refused when the agent replays a trace.
