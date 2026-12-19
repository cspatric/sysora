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

1. The collectors read the host and the agent adds its own vitals (see below).
2. The samples go into the `SeriesStore`, a bounded set of ring buffers.
3. Every observer in the `Pipeline` looks at the round: thresholds, forecasts, anomaly and shift detectors, and every model that was installed with the agent. A model is one more observer, not a separate system.
4. Findings are grouped into incidents per domain.
5. Findings and incident changes become records, are redacted, and are published to every sink, tagged with the resource the agent runs on.
6. The status file is rewritten and stale series are evicted.

`run` keeps a deadline schedule, so a slow round does not shift the cadence. A round that overruns the interval skips the missed rounds instead of bursting.

Nothing in a round can stop the agent. A collector that fails is isolated and backs off, an observer that panics is disabled after three faults in a row, a sink that fails is counted and skipped, and a status file that cannot be written is logged once. The agent reports each of these on itself.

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

Sinks implement `Sink`. The built in ones write JSON lines to stdout or to a size rotated file, and `MemorySink` collects records for tests. Delivery is best effort per sink: a failing sink drops the records of that round and is retried on the next one, and `agent.sink_errors_total` counts the loss.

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

The collectors add the process level numbers `agent.memory_rss_bytes`, `agent.cpu_percent`, `agent.open_files` and `agent.threads`. The default rules raise findings in the `agent` domain when these leave their budgets. `sysora_agent::metric::catalog()` lists the vitals above.

## Models

The agent opens the pack in `models.dir`, verifies every digest, loads what fits in `models.memory_budget_mb` and adds one observer per model. It never fails because of models: a disabled setting, a missing directory, an unreadable manifest, a tampered file or a model over budget each leave the agent running on the statistical observers, and the outcome is visible as `ModelsStatus` and in the status file.

## Extending the agent

`AgentBuilder::sink` and `AgentBuilder::observer` add your own sinks and observers next to the built-in ones. A custom observer is scheduled, isolated and reported like any other: it shows up in the status file, its findings open incidents, and three panics in a row disable it without stopping the agent.

`examples/custom_observer.rs` is a complete program with an observer and a sink. It runs three rounds against the host it is started on:

```console
$ cargo run -p sysora-agent --example custom_observer -- 80
```

## Status file

When `status.enabled` is set, the agent rewrites `status.path` after every round, atomically, with a JSON `StatusReport`: version, state, the process id (`pid`), collector health, observer statistics, models, sinks, store counters and the open incidents. `StatusReport::liveness` calls the agent stale when the file is older than three intervals, and a stopped agent writes `running: false`. This is what `sysora health` reads, so it works as a container or Kubernetes probe without opening a port. `pid` is optional, so a file from an earlier version still loads, and `sysora agent start` and `sysora stop` use it to find the agent.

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

## Cloud and containers

The agent is meant to run as a `DaemonSet` or as a service on a virtual machine.

- `Environment::detect` finds the cloud provider, the orchestrator, the container runtime and the pod identity from files and environment variables only. It never calls a metadata service, so nothing leaves the host.
- Records go to stdout and logs go to stderr, which is what every container platform collects.
- With `hostPID`, a mount of the node's `/sys` and `/`, and `paths.sys`, `paths.root` and `collectors.filesystem.mounts_file` pointed at them, one pod observes its whole node. Keep `paths.proc` as `/proc` with `hostPID: true`.
- Memory is bounded by the store limits and the model budget, and the agent needs no privileges beyond read access to those files.

## Embedding

```rust,ignore
let shutdown = Shutdown::listen()?;
let mut agent = Agent::builder(Config::load("/etc/sysora/sysora.toml")?)
    .sink(MyForwarder::new())
    .build()?;
agent.run(&shutdown);
```

`Shutdown::listen` turns `SIGINT` and `SIGTERM` into a graceful stop. `Shutdown::new` gives a handle you can trigger yourself. Reloading the configuration without a restart is not implemented yet, and the agent does not handle `SIGHUP`, so that signal ends it at once.
