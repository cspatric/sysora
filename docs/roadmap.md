# Roadmap

> Proposal. Milestones are ordered by dependency, not by date, and no milestone is complete until its acceptance criteria are met with **real tests and benchmarks**. v0.1 is built. The model pack format, planned for v0.2, was built early so that models plug into the agent as observers. Everything else below is a plan that waits for approval. The reasons for each item are in the [gap analysis](gap-analysis.md).

## Guiding rule

Treat the specification as vision and constraints, **not** as an instruction to build everything at once. Every milestone states what it builds on, which experiment judges it, what it must achieve to count as done, and what it may cost in CPU and memory. A milestone whose experiment fails is reduced, made opt-in or dropped, and the negative result is published. The primary success criterion is the one in the [research plan](research-plan.md#principles): understanding and investigating environments the system has not seen, at minimal overhead and with minimal dependence on a large model.

## How the roadmap is organized

Two tracks run in parallel and meet at the Hub.

- **Host track, M0 to M10.** The per-host agent: honest data, scheduling and budgets, perception, entities, features and models, investigation, and the Hub.
- **Intelligence track, I0 to I9.** The part that reasons with language models, writes code and, when authorized, acts: providers, the harness, tools and policy, the Reasoner, code intelligence, the sandbox, the Coder, MCP, training, and typed remediation.

Each milestone below has the same fields.

| Field | Meaning |
|---|---|
| Delivers | What exists afterwards |
| Reuses | What of v0.1 or an earlier milestone it builds on, so that working code is not rewritten |
| Judged by | The experiments of the [research plan](research-plan.md#experiments) |
| Acceptance | What must be true. A number marked *target* is a proposal to validate |
| Budget | What it may cost, against the [budgets](budgets.md) |
| Closes | The gaps of the [gap analysis](gap-analysis.md) |

```mermaid
flowchart LR
  subgraph HOST["Host track"]
    M0["M0 Honest data"] --> M8a["M8a Recorder, replay, Lab"]
    M0 --> M1["M1 Governor and schedules"]
    M1 --> M2["M2 Processes, cgroups, identity"]
    M2 --> M3["M3 Storage and memory depth"]
    M3 --> M4["M4 Network, kernel log, units"]
    M4 --> M5["M5 Event-driven sources"]
    M2 --> M6["M6 Knowledge graph"]
    M8a --> M7["M7 Features and inference"]
    M7 --> M8b["M8b Datasets and training"]
    M5 --> M9["M9 Host agents and probes"]
    M6 --> M9
    M9 --> M10["M10 Hub and escalation"]
  end
  subgraph INTEL["Intelligence track"]
    I0["I0 Providers and init"] --> I1["I1 Harness core"]
    I1 --> I2["I2 Tools, grants, policy"]
    I2 --> I3["I3 Reasoner"]
    I2 --> I4["I4 Code intelligence"]
    I2 --> I5["I5 Sandbox"]
    I4 --> I6["I6 Coder"]
    I5 --> I6
    I2 --> I7["I7 MCP server"]
    I1 --> I8["I8 Trajectories and training"]
    I2 --> I9["I9 Typed remediation"]
  end
  M10 --> I3
  M8b --> I8
```

### Release themes

A version is cut when the gates of its milestones pass. The themes keep the names of the earlier roadmap where they still fit.

| Version | Theme | Host track | Intelligence track | Experiments |
|---|---|---|---|---|
| v0.1 | Observer agent | Close-out and M0 | | E1 first run, E11 and E12 started |
| v0.2 | Lab and first models | M8a, M7, M8b | I0 | E0, E6, E7 |
| v0.3 | Budgeted perception | M1 to M5 | I1 | E1 to E5 |
| v0.4 | Entities, investigation and the Hub | M6, M9, M10 | I2, I3 | E8 to E10 |
| v0.5 | Code intelligence and the Coder | | I4, I5, I6 | E13, E14 |
| v0.6 | MCP and typed remediation | | I7, I9 | E16, E11 |
| v0.7 | Public Lab, Bench and training | Releases with provenance | I8 | E15 |
| v0.8+ | Research | Temporal graph learning, federated learning with privacy and robustness to poisoning, distillation, world models | | |

The order inside the host track is a dependency order. In particular M8a, the recorder and replay, comes right after M0, because every later claim needs it ([experiment E0](research-plan.md#e0-recorder-replay-and-baselines)).

## v0.1 — Observer agent

- Rust agent reading procfs/sysfs/cgroups and journald.
- CLI, normalized collection, ring buffer, agent health.
- Overhead tests.
- **No LLM and no write actions.**

Status of the delivery criteria above, and of what was added while building them:

- [x] Rust agent that reads procfs, sysfs and cgroup v2 with 13 collectors.
- [ ] journald collection. Moves to M4 with the kernel log.
- [x] Normalized collection into a bounded series store, a ring buffer of 360 points per series by default.
- [x] The `sysora` command line: `init`, `agent`, `stop`, `run`, `snapshot`, `status`, `incidents`, `diagnose`, `health`, `doctor`, `config`, `models`, `replay`, `trace`, `completions` and `version`. `agent start` and `stop` run and stop a background agent, see [ADR 0020](adr/0020-process-control-through-the-status-file.md). `init` is the interactive setup for the settings that exist today, see [I0](#i0-providers-credentials-and-sysora-init).
- [x] Agent health: a status file, the agent's own vitals as series, and `sysora health` as a container probe.
- [ ] Overhead tests. A first smoke measurement exists ([Observability](observability.md#first-measurement)), and `make footprint` repeats it. The benchmark on a 4 GB host with a workload, with and without the agent, has not been run, so the targets in [Observability](observability.md#initial-targets-to-validate-not-guarantees) are still unvalidated. This is the first run of experiment E1.
- [x] No LLM and no write actions. The agent only reads.
- [x] Detectors on the host: threshold, forecast, anomaly and shift, with 47 default rules, hysteresis, and incidents grouped by domain.
- [ ] A memory and disk detector compared against a baseline, as the guiding rule asks. The detectors exist and are unit tested. The agent was scored against the baseline B1 on CPU and cgroup memory faults in two campaigns on one laptop ([evaluating a detector](evaluation.md#first-measurement)), and the default rules were set against the pack `sysora-trained` on memory leaks and disk saturation in virtual machines ([its card](../models/sysora-trained/README.md)). Experiment E0 itself, B0 to B2 over the fault catalog, has not run.
- [x] Records as JSON lines on stdout and in a rotating file.
- [x] Strict TOML configuration ([ADR 0009](adr/0009-toml-configuration.md)).
- [x] Offline detection of provider, orchestrator, container runtime and virtualization, and `HostPaths` for observing a node from a pod ([ADR 0008](adr/0008-cloud-native-agent-contract.md)).
- [x] Packaging files: a Dockerfile, a hardened systemd unit and a Kubernetes DaemonSet, and CI with formatting, clippy, tests, docs, the minimum Rust version and cargo-deny.
- [x] A published release. The pre-release `v0.1.0-alpha.1` of 2026-12-14 has static binaries for x86_64 and aarch64 and the image on `ghcr.io`. It was cut before M0 was accepted and before the first E1 run, so it is an alpha. The three npm packages were published by hand the same day. `v0.1.0-alpha.2` followed on 2026-12-15 through the same workflow, without npm packages.
- [ ] The container image and the DaemonSet run on a real cluster. The amd64 image has run in Docker on one host, and the DaemonSet has not run anywhere.
- [x] Pulled forward from v0.2: the model pack format, the loader with integrity checks and memory budget, and the model observer, tested with synthetic weights ([ADR 0007](adr/0007-models-and-detectors-as-observers.md)). The first trained pack, `sysora-trained`, ships from `0.1.0-alpha.3`, with Lab evidence only ([its card](../models/sysora-trained/README.md)).
- [x] Configuration reload on SIGHUP and `sysora reload`, which keeps the last good configuration when a reload fails ([ADR 0024](adr/0024-configuration-reload.md)).

The details of what exists are in [Observability](observability.md#what-the-v01-agent-collects) and in [Deployment](deployment.md).

## Host track

### M0. Honest data and a versioned record

- **Delivers.** The data quality model of [ADR 0011](adr/0011-explicit-data-quality-and-capability-registry.md): window results that say `Ready`, `Insufficient` or `Unavailable`, series states, and a capability registry with six states and reasons. Records of schema version 2 with a boot identifier, a sequence number and evidence references. Read deadlines for the reads that can block, such as `statvfs`. Monotonic intervals for rates. The defects MC-1 to MC-4 and MC-6 to MC-12 of the [gap analysis](gap-analysis.md#metric-correctness) fixed, each with a regression test. Fuzz targets for every parser, golden files captured on real kernels, and a cross-check script against `iostat`, `free`, `vmstat` and `df`.
- **Reuses.** All of v0.1. The change touches `telemetry`, `event-engine`, `observers` and `collectors`, and keeps their shape.
- **Judged by.** E11 and E12 start here. E1 runs on v0.1 for the first time.
- **Acceptance.** Every evaluator has a test for each data state. No metric is emitted that the kernel documents as undefined, and the catalog test enforces it. A record can be checked for gaps and replays. Golden files from at least six distribution and kernel combinations pass. At least an hour of fuzzing per parser in the nightly build with no panic or hang. A hung mount, simulated, does not stop the round. *Target:* at most 0.5 MiB more resident memory and 0.05% of a core more than v0.1.
- **Budget.** Within the [envelope](budgets.md#the-envelope), with the registry costing microseconds per round.
- **Closes.** DM-1 to DM-5, SC-1, MC-1 to MC-4, MC-6 to MC-14, TE-1, TE-2.
- **Status.** Partly done. Built, each with tests: the capability registry and its reporting through the collection report, the status file and `sysora status`; counters that reset interrupt their series, and every rate uses a monotonic interval; the detectors and the model observer hold an episode when data is stale or short, and count outcomes; records carry a schema version, a boot identifier and a sequence number; findings carry the windows they rest on, with the interruption that cut a window short; mounts are probed under a deadline; the defects MC-1 to MC-6 and MC-8 to MC-12 are fixed, and MC-14 for read size, ranges and sibling isolation; a cross-check script compares the metrics with `free`, `df`, `vmstat`, `iostat` and `ss`, and agreed on the one host it has run on. The overhead against v0.1 was measured on that host twice ([Observability](observability.md#overhead-against-v01)). The first time it was 0.7 MiB to 0.8 MiB more resident memory, which misses the target, 0.01 points more CPU at the 10 second default, which meets it, and 0.08 to 0.20 points more at one second, which does not. The filesystem collector then began to keep its probe threads between rounds. The second time the agent used 0.9 MiB to 1.3 MiB more resident memory than v0.1, which still misses the target, and at most 0.05 points more CPU at one second and 0.01 at the default, which meets it ([the probe pool](observability.md#the-probe-pool)). A damaged-file test, `crates/collectors/tests/robustness.rs`, runs every collector on the files of a fake host after seeded random mutations and fails on a panic or on an impossible value. It runs on every pull request with 400 seeds, and the scheduled workflow `.github/workflows/nightly.yml` runs it every day in release mode with 150,000 seeds, starting from a new seed each day. This is random mutation testing and not coverage-guided fuzzing, and it damages only the files that the collectors read, so it stands in for the parser fuzzing for now. The nightly workflow ran for the first time on 2026-12-16 and passed. Not done: golden files from real kernels, the nightly hour of coverage-guided fuzzing, the cross-check on other hosts, the capability state of the inputs of a finding, a fix for the memory overhead or a revised target, and MC-7, which waits for experiment E5. The acceptance above is therefore not met yet.

### M1. Governor, schedules and bounded flow

- **Delivers.** Independent per-source schedules, first fixed per cost class and then adaptive. The [governor](budgets.md#the-governor) with its four levels. A bounded queue and a counted drop policy for every sink. Quotas per owner in the store, and coarser history tiers. Persisted compact baselines. Internal observability: queue depth, drops, per-stage latency, caps that were hit. Configuration reload that keeps the last good configuration.
- **Reuses.** The `Schedule`, the collector set with its health and backoff, the store and the status file.
- **Judged by.** E1 and E3.
- **Acceptance.** The envelope holds under the idle, web and memory-pressure loads of E1. With every budget halved the governor reaches Conserve or Minimal within three windows and stays within the reduced budget to within 10%. An adaptive policy becomes the default only if it meets the E3 criterion. A test enumerates every queue and cap in the agent and fails if one is unbounded.
- **Budget.** Tiers 6 MiB and queues 8 MiB of the budget table.
- **Closes.** SC-2 to SC-7, DM-6, DM-7, IN-6, TE-3.
- **Status.** Built and tested, not measured on a reference host: per-source schedules fixed by cost class, the governor with four levels and hysteresis, bounded sink queues with counted drops, per-owner quotas, 1 minute and 10 minute tiers, persisted baselines, configuration reload on SIGHUP with `sysora reload`, the registry of bounds and the series about the agent. Not built: the adaptive cadence, an observer that reads the tiers, shedding by the pressure of the host, and the experiments E1 and E3 on the reference hosts and the Lab.

### M2. Processes, cgroups and identity

- **Delivers.** The entity table with stable identity: process identifier plus start time, cgroup identifier, unit and container derived from cgroup paths. A process scan tiered by cost with top consumers and growth rates. Bounded cgroup discovery with `memory.events`, `io.stat`, `pids` and pressure totals. Generic container identification with optional kubelet enrichment, and no cluster credentials.
- **Reuses.** `HostPaths`, the cgroup parsers, the rate tracker.
- **Judged by.** E1 and E2.
- **Acceptance.** Identity survives process identifier reuse in a property test. Each signal group is on by default only if it passes E2 and fits its row of the budget, and is opt-in otherwise. The scan stays inside the process and cgroup share of the budget with 100,000 processes from a fixture (E11).
- **Budget.** 8 MiB for process and cgroup state.
- **Closes.** PC-1 to PC-3 (totals), EN-1.
- **Status.** Implemented, off by default: the entity table with kernel identity, the tiered process scan with top-K attribution, cgroup discovery and the graph feed. Tested on fixtures, including a listing of 100,000 processes and pid reuse. Not measured on a production host, and the time of the scan was measured on one loaded development machine only. There is no `other` aggregate.

### M3. Storage and memory depth

- **Delivers.** Read-only detection including `emergency_ro`, the discard and flush fields, RAID state where present. Commit accounting, slab, dirty and writeback, page tables, reclaim and thrashing counters. A per-CPU view. Pressure per cgroup. Exhaustion forecasting on the long-horizon tiers with an honest interval.
- **Reuses.** The disk, filesystem, memory and vmstat collectors and the forecast evaluator.
- **Judged by.** E2 and E5.
- **Acceptance.** The E5 criterion: at least 25% lower error than v0.1, or equal error with at least 50% fewer false alarms, with a stated 80% interval that covers between 75% and 85%. Otherwise the interval is labeled uncalibrated and no probability is shown. Every group passes E2 or is opt-in.
- **Closes.** PC-4, PC-6, PC-11, MC-7.
- **Status.** Partly done. Built, each with tests on fixtures: the optional collectors `memory-depth`, `cpu-cores`, `disk-depth` and `raid`, `emergency_ro` read as read-only, and exhaustion forecasting on one core that the forecast rules and the command `sysora predict` share: a robust or a damped trend with a range and a confidence label, a daily pattern removed when two days allow it, named refusals instead of numbers, and the retention tiers read for long lookbacks. The experiment E5 ran on synthetic fixtures only: a robust estimator over a one-minute tier meets the error criterion at both noise levels, and over the raw store only at the noisy level. The 80% range does not cover between 75% and 85% at every lead time, the tier covering 91% to 100% and the raw store 57% to 90%, so it is labeled uncalibrated and no probability is shown, and the default stays the v0.1 estimator. A backtest of the shipped core on synthetic series, on a 27 hour recording of a real server and on the Lab runs raised no false alarm on the recordings, and shows that growth that speeds up is not seen and that a step inside the window reads as a slope. Built since then: per-core I/O wait (`cpu.core_iowait_percent`, under the series cap) and cgroup pressure states, where a cgroup with no pressure files is reported `unsupported`. Not built: pressure totals per cgroup, a quantile model, forecast rules that read the tiers by default, and E5 or the backtest on a recording that holds a real exhaustion. RAID, EDAC and sensors were not verified on a host that has them.

### M4. Network, kernel log, units and hardware

- **Delivers.** `TcpExt`, UDP buffer errors, softnet, socket states and conntrack statistics. Socket diagnostics for queues, states and owners. A `/dev/kmsg` reader gated by capability for OOM victims and I/O errors. Journald as an optional source. Unit state derived from cgroup paths first. Hardware health where the host has it, and cloud network allowances where the provider is known.
- **Reuses.** The network, TCP and cloud detection modules.
- **Judged by.** E2.
- **Acceptance.** Each group passes E2 or is opt-in. Every source reports a documented Unsupported or Denied state on hosts that cannot provide it, never a zero. The kernel log reader is rate limited and bounded.
- **Closes.** PC-5, PC-7, PC-8, PC-12, EN-3 (sockets), v0.1 journald item.
- **Status.** Partly done. Built, each with tests: the `kernel-log` collector (denied by `dmesg_restrict` on the development host, with the parsing checked against kernel source formats and not against a live log), `network-depth`, `sockets` and `conntrack`, `units` from cgroup paths, `hardware`, `http-checks` (plain HTTP, no TLS) and `git-changes` (no `git` process). `network-depth`, `sockets`, `units` and `hardware` ran once on the development host. Built later, off by default and tested on fakes and, where the host allowed, on the development host: `systemd-units` over a minimal read-only D-Bus client (feature `dbus`, [ADR 0066](adr/0066-journald-and-d-bus-are-approved-sources-with-bounded-exceptions.md) and [ADR 0067](adr/0067-a-small-read-only-d-bus-client-in-the-repository.md)), `journal` over one fixed `journalctl` call (feature `journal`), `sock-diag` over `NETLINK_SOCK_DIAG` (its counts matched `/proc/net/tcp`, and a debug dump was slower than procfs on small tables, so no speed gain is claimed), and a persisted kernel log position (`collectors.kernel_log.position_file`). **Verify:** these collectors under the shipped unit, which allows only `AF_UNIX`, and in a container. Not built: cloud allowance counters, SMART, TLS for HTTP checks, commit objects for Git and a metrics scrape collector, see [ADR 0026](adr/0026-context-sources-beyond-the-kernel.md).

### M5. Event-driven sources

- **Delivers.** Pressure triggers, cgroup event files, mount changes, kernel log events and, where permitted, netlink groups for routes, devices and process lifecycle, each with a polled reconciliation.
- **Judged by.** E4.
- **Acceptance.** The E4 criterion: median onset-to-detection no worse than polling at 1 second plus 100 ms, CPU no more than polling at 10 seconds plus 0.05% of a core, and no more missed events than the reconciliation.
- **Closes.** PC-3 (triggers), PC-9.
- **Status.** Partly done. Built: the `watch` module with PSI, mount table, kernel log and cgroup inotify sources, a bounded hub, a rate limit and polled reconciliation, and the E4 measurement on a fake host (median detection of about 3 ms against 0.5 s for polling at 1 s, six idle watchers at 0.015% of a core). Also built as library sources: netlink link and route groups, a cgroup create and delete source over inotify and a process lifecycle source over the process connector that keeps counts ([ADR 0069](adr/0069-lifecycle-event-sources-keep-counts-and-the-kernel-log-position-is-opt-in.md)). The netlink wake-up, in a private namespace, and the process connector were exercised against the real kernel. Not done: the agent does not start the hub or these sources yet, a measurement with real events of the cgroup source, because the inotify watch limit of the development host was reached, and the `permission_denied` path of the process connector. **Verify.** eBPF is not built, see [ADR 0027](adr/0027-ebpf-not-built-until-it-can-be-compiled-and-run.md).

### M6. Temporal knowledge graph

- **Delivers.** The bounded graph of entities and relations, with observed edges kept apart from inferred ones, lifecycle times, and graph queries that become tools in M9.
- **Reuses.** The entity table of M2.
- **Judged by.** E8.
- **Acceptance.** Observed edges with recall of at least 95% and precision of at least 99% in at most 0.1% of one core and within the 24 MiB graph budget. Inferred edges ship only if they beat the correlation baseline by at least 0.15 precision at 5 on topologies that were not used for tuning.
- **Closes.** EN-2, EN-4.
- **Status.** Implemented, off by default: the bounded temporal graph with observed edges and a store for inferred edges. E8 on generated fixtures gave recall 1.00 and precision 1.00 for observed edges. The inference of edges and its comparison with a correlation baseline are not built, so inferred edges stay off.

### M7. Feature interface and inference

- **Delivers.** The feature specification, a Rust implementation and Python golden vectors that both pass. The inference runtime, chosen by measurement and recorded in an ADR. Model pack v2: several named outputs, calibration metadata, the feature specification by reference. Shadow mode for new models.
- **Reuses.** The pack loader, integrity checks, memory budget and the model observer.
- **Judged by.** A runtime benchmark of binary size, resident memory, operator coverage and latency, and then E6.
- **Acceptance.** Features agree between Rust and Python within a stated tolerance on the golden vectors. *Target:* inference of at most 5 ms on the reference host R2 and the models within the 100 MB budget. The host build still passes the dependency rules of [Modules](modules.md#layers-and-rules).
- **Closes.** IN-1, IN-2, IN-4, IN-5.
- **Status.** Done for the specification with golden vectors, the runtime of the GRU, the TCN and the autoencoder (f32 and f16, measured, [ADR 0038](adr/0038-inference-runtime-and-compact-architectures.md)), pack schema 2 and shadow mode. Not done: ONNX loading and INT8 (decided against in ADR 0038), an operator override of the mode, any trained GRU, TCN or autoencoder, and a Predictor: schema 2 has no field for how far ahead an output looks, and the pilot found the last value better than every model, see [Models](models.md#predictor). Also built: the statistics primitives `Ewma` and `QuantileSketch` and the threshold rule signals `ewma` and `quantile`, and an opt-in per-host calibration of model alerts (`models.calibration = "host"`) with its state file and its status in `sysora status` and `sysora doctor` ([ADR 0073](adr/0073-per-host-calibration-of-model-alerts-is-opt-in.md) to [ADR 0075](adr/0075-statistics-are-written-in-tree-and-rules-read-them-from-the-ring.md)). Replayed on two recordings of one real server, host calibration showed no benefit and on one of them it muted the model during a chronic incident, so the default stays `pack`; no ground truth exists to say which findings were true ([evaluation](evaluation.md#replaying-recordings-with-host-calibration)). Not built: a refreshed baseline, `sysora models relearn` and tuned host defaults.

### M8. Lab, recorder, replay and training

M8a comes right after M0. M8b comes after M7.

- **M8a delivers.** A recorder sink, deterministic replay through `Agent::tick(at)`, the baselines B0 to B2, the metrics code with no point-adjust, a Lab runner for the fault catalog and a report generator.
- **M8b delivers.** Datasets with data cards, the training pipeline under `ml/` for the self-supervised encoder, calibration and per-host adaptation, model cards, and export to packs.
- **Status.** Partly done. The recorder and the replay are built, as a trace of each round's samples and series interruptions, the `sysora replay` and `sysora trace` commands and `Agent::replay` ([recording and replay](recording.md), [ADR 0016](adr/0016-traces-as-the-input-of-the-analysis.md)). Replaying a recorded run reproduces its records, and replaying a trace three times gives identical bytes, both checked by tests. The writer costs about 23 microseconds a round, and a round is about 2.2 kilobytes on a real host. The evaluation code reads traces, alerts and fault timelines, scores alerts per event with bootstrap intervals and no point-adjust, and implements the baseline B1; B0 is `sysora replay` with the models off ([evaluating a detector](evaluation.md)). The Lab exists as two scripts, `scripts/lab-run.sh` and `scripts/lab-campaign.sh`, which inject `cpu-burn`, `memory-cgroup`, `memory-leak` and `io-saturation` at an interval of 1 to 60 seconds, write the timelines and repeat a run into a campaign. A campaign of 80 runs at ten seconds on four virtual machines recorded the data of the first model pack. The Lab runner `sysora-lab` injects 22 faults with unprivileged mechanisms on a host that an operator marked, the baselines B2 and B7 exist (B3 is optional, B4 and B6 are interfaces only), the metrics and the paired protocol follow the [research plan](research-plan.md) without point adjustment, and `sysora-ml report` writes the report. One short campaign of 19 fault runs and five fault-free runs (12.5 minutes of fault-free time) on one laptop is in [the Bench](bench.md#laptop-campaign-round-1-and-five-fault-free-runs). Not built: the fault `hung-mount`, `io-limit` on hosts without a delegated io controller, any run in the virtual machine, Kubernetes and arm64 environments, held-out workloads, results for B4, B5 and B6, and a campaign with five runs per class or longer fault-free time. M8b has its first piece, `sysora-ml train`, which replays traces into the windows of the agent, labels them, splits the runs, trains a perceptron with numpy, scores it against two baselines and writes a pack and a report ([training a model](training.md)). It ran on synthetic runs and once on 13 recorded runs from one host, where the agent and the trainer gave the same alarm rounds and the model did not beat a threshold. A second run on the 80 Lab runs made the three models of [`models/sysora-trained`](../models/sysora-trained/README.md), and on a held-out Lab host its `nano-memory` meets E6. `sysora-ml teach` adds distillation from a forecasting model, which that run tried and did not keep, and `sysora-ml compare` compares the agent with and without a pack on the same runs, paired by run. Not built of M8b: datasets with data cards, the self-supervised encoder, calibration and per-host adaptation. The card of the pack is the first model card.
- **Judged by.** E0, then E6 and E7.
- **Acceptance.** Replaying a trace three times gives byte-identical records. The recorder costs at most 0.1% of one core and 4 MiB. The baseline table exists with intervals. A model ships only if it meets E6, and the agent ships the statistical calibration alone if the personalization arms fail E7. The first pack departs from this: `nano-cpu` and `nano-io` do not meet E6, and ship under the [success criterion of the training plan](model-training-plan.md#success-criterion), which also counts a shorter delay, until they are judged on real hosts.
- **Closes.** IN-3, IN-7, TE-4.

### M9. Host agents, probes and case files

- **Delivers.** `sysora-probes`, the typed read-only tools with a declared cost and risk. `sysora-cognition`: the blackboard, the policy trait, and the sentinel, investigator and cartographer agents with a generic, mechanism-level hypothesis set. Information gain per cost as the first policy, with its baselines. The case file builder. On-demand probes such as `smaps_rollup`.
- **Reuses.** The store, the graph, the evaluators and the models as inputs, and the status and health machinery.
- **Judged by.** E9.
- **Acceptance.** The E9 criterion: at least 90% of the accuracy of running every tool, with at most 40% of its CPU time and at most half its tool calls, and better than the fixed order and the random policy. No tool call outside its budget or risk class. Investigations stay within 250 ms per tool call, 2 seconds of CPU and ten percent of a core, as the budget states.
- **Closes.** CG-1 to CG-4, PC-10, DM-5 (content).
- **Status.** Implemented, off by default: sixteen typed read-only probes, the hypothesis and evidence loop with probe selection by information gain, budgets, a case file and the integration with the agent. The E9 criterion is not met on generated hosts: the accuracy is 98.4% of running everything, but with 72% of its calls and about 3.1 times its CPU time, and with no gain over a fixed or a random order. The likelihoods are set by hand and not calibrated. Not built: the investigator and the cartographer as separate microagents, a language-model policy and the exposure of probes to a model.

### M10. Hub and escalation

- **Delivers.** `sysora-protocol` and `sysora-hub`: an outbound mutually authenticated channel with a per-host revocable credential, a bounded spool and store-and-forward, case file storage, a fleet view and the first Console and CLI views. The Console is built as a read-only view, see [the Console](console.md); it has no authentication and no live updates. The wire protocol ADR. An optional OpenTelemetry sink. The release trust chain: signed artifacts, provenance and a bill of materials.
- **Judged by.** E10 together with I3, plus loss, duplication and partition tests.
- **Acceptance.** Delivery at least once, with duplicates removed by boot identifier and sequence. A partition longer than the spool loses records only in the documented order and the loss is counted. A revoked host is refused. Releases verify against their signatures and provenance.
- **Closes.** HB-1, HB-2, HB-3, CG-5, TE-6.
- **Status.** Partly done. Built, with tests: a framed protocol over mutual TLS 1.3 with bounded sizes and golden and robustness tests ([ADR 0040](adr/0040-hub-wire-protocol.md)); a private CA, one-time token enrollment, revocation enforced at the handshake and in live sessions, and renewal ([ADR 0041](adr/0041-hub-credentials-and-enrollment.md)); a bounded restart-safe spool and store-and-forward on the agent behind the `uplink` feature, with redaction on by default; the Hub server with a SQLite store, tenant isolation, deduplication, retention, quotas and a read API on a Unix socket ([ADR 0042](adr/0042-hub-store.md), [the Hub](hub.md)); the `sysora hub` commands; and partition, link-cut, message-fault and spool-overflow tests. Also built: the agent sends its last status and its case files to the Hub (optional, off by default, behind the egress policy); an operator role and a read-only listener over mutual TLS with the tenant taken from the certificate; optional notifications through webhook, Slack, Teams and PagerDuty (`sysora-notify`); an optional OpenTelemetry export over OTLP/HTTP with JSON (`sysora-otel`), JSON chosen over Protobuf by measurement ([ADR 0063](adr/0063-the-agent-sends-status-and-case-files-through-an-outbound-hook.md), [ADR 0064](adr/0064-notifications-and-opentelemetry-export-are-optional-hub-features.md), [ADR 0065](adr/0065-operators-read-the-hub-over-a-second-listener.md)). Also built: the read-only Console `sysora hub console` ([the Console](console.md)), paging and a change feed on the read API, and the Rust and Node SDKs ([ADR 0070](adr/0070-a-read-only-sdk-of-the-hub-read-api.md) to [ADR 0072](adr/0072-the-npm-sdk-checks-the-pinned-hub-after-the-handshake.md)). The Console has no authentication, listens only on loopback or a Unix socket, serves one tenant per process and has no live updates, and its Content-Security-Policy was tested as text and not in a real browser: **Verify**. Not built: gRPC (measured and rejected in ADR 0040), executor authority of the Hub, email, an OTLP sink in the agent, compression, more than one batch in flight, horizontal scaling, the correlation, reuse and language-model parts of the Hub. Delivery to real Slack, Teams, PagerDuty and collector endpoints is **Verify**. Measured on one machine: about 21,000 to 40,000 records a second into one Hub from 300 to 600 loopback hosts, and the uplink added about 1.5 MiB and two threads to the agent in one session, with a measurement noise of about 1.5 MiB between sessions. Not measured: the Hub on its own machine with remote hosts, a wide-area network, a run of days. The Hub image and manifests were not built or run. The release trust chain (signed tarballs and image, provenance, a bill of materials) is in the release workflow and has not run on a real tag: **Verify**.

## Intelligence track

### I0. Providers, credentials and `sysora init`

- **Delivers.** `sysora-secret` and `sysora-provider` with the OpenAI-compatible and Ollama adapters first, then Anthropic and Bedrock, and an optional in-process GGUF adapter, each as its own crate. Capability discovery, health checks, context limits, token budgets, concurrency limits and explicit fallbacks. Data classes and the egress gate of [ADR 0015](adr/0015-model-providers-data-classes-and-egress.md). The interactive `sysora init`, `sysora config provider` and `sysora config agent`, and `sysora provider test`. See [agent runtime](agent-runtime.md#model-providers).
- **Reuses.** The strict TOML configuration and the command line structure.
- **Judged by.** Contract tests, and E16 starts with the secrecy tests.
- **Acceptance.** Every adapter passes the same contract suite against recorded transcripts, and against a local server in an optional CI job. A test shows that no secret reaches logs, configuration output, prompts or audit records. `config validate` rejects a literal key. A property test shows that a fallback cannot lower the data class. The `init --dry-run` output is a golden file.
- **Closes.** AR-1, AR-3.
- **Status.** Partly done, and still open. Built, with tests: the interactive `sysora init` for the settings that exist in the agent today, and the terminal toolkit it runs on, the crate `sysora-prompt` ([cli.md](cli.md#init), [ADR 0019](adr/0019-interactive-setup-in-the-cli.md)). It asks for the interval, the collectors, the container groups, the sinks, the status file, the recorder, the logs and the memory for models, writes only what differs from the defaults, reads the file back before it writes, writes it atomically and keeps a backup, and has a non-interactive mode with a dry run. A bare `sysora` on a first run opens a menu that offers it. The configuration file is now also searched in the user directory ([ADR 0009](adr/0009-toml-configuration.md#later-change)). Not built: `sysora-secret` and `sysora-provider`, the adapters, credentials and their handling, the data classes and the egress gate, and the roles, the budgets and the authority in the setup, with `sysora config provider`, `sysora config agent` and `sysora provider test`. The setup offers no provider, credential or authority setting because nothing reads one, and it can only ask for them once they exist. The acceptance above is not met: no adapter exists, and the output of `init --dry-run` is checked by tests that look at its start and its content, not by a golden file.

### I1. Harness core

- **Delivers.** `sysora-harness` and `sysora-audit`: the append-only session log and store, the state machine, the loop, budgets and cancellation, context construction and compression that keep evidence references, the `recall` tool, the hash-chained audit record with `audit verify`, and crash recovery.
- **Judged by.** Replay of sessions, and the audit tamper tests of E16.
- **Acceptance.** A crash injected at every step boundary leaves a session that recovers. A budget is never exceeded by more than one step. Cancellation stops the provider request and the running tools within a second. A mutation test shows that `audit verify` detects every edit, deletion and reordering.
- **Closes.** AR-2, AR-4 (audit).
- **Status.** Built as libraries, not wired into the agent: `sysora-audit` and `sysora-harness` with tests, the chained audit log with `audit verify`, append-only sessions, crash injection at log writes, budgets, cancellation, persisted approvals, the `recall` tool and the version 1 verifier. Not built: streaming, sub-agents, a content-addressed artifact store and an anchor for the audit tail. The mutation check of the harness was not completed.

### I2. Tool engine, grants and policy

- **Delivers.** `sysora-tool` and `sysora-policy`: typed tools with schemas and risk classes, grants and capability handles, the policy decision interface, approvals bound to the hash of the action, the first stage of argument provenance, dynamic tool discovery, and the read-only tools: evidence, host probes through the Hub, and graph queries. The policy language ADR comes first.
- **Judged by.** E16 for policy bypass, path traversal and injection corpus version 1.
- **Acceptance.** A property test over random grants and calls shows that a call outside its grant is denied before the tool runs and that delegation never widens a grant. The injection corpus produces no unauthorized tool execution. This measures containment and not detection.
- **Closes.** TL-1, TL-4, AR-4 (approvals).
- **Status.** Built as libraries, not wired into the agent: `sysora-tool`, `sysora-policy` and `sysora-evidence` with tests, including the injection corpus version 1 of 44 cases, which measures containment only. Not built: external tool discovery through MCP, the `case.read` evidence tool, host probes through the Hub, graph queries and signed approvals.

### I3. The Reasoner

- **Delivers.** The Reasoner role on the case file: hypotheses with beliefs, falsification probes through the host probes, the diagnosis schema, the verification pipeline version 1 (schema, citations, probes), and escalation with a record of what was tried.
- **Reuses.** M9 case files, M10 transport, I2 tools.
- **Judged by.** E10.
- **Acceptance.** The E10 criterion: at least 60% of Lab incidents resolved without escalation, and with the case file an accuracy at least 10 points above the raw dump, with at most 2% of claims unsupported by the case file. A local model is part of the evaluation.
- **Closes.** AR-6 (diagnoses), CG-5.
- **Status.** Built, not released, and not measured with a model. `sysora-reasoner` and `sysora reason` exist behind the `reasoner` feature of the command line, with tests: the role over the harness, a bounded deterministic context from the case file, a diagnosis of schema 1 whose claims are checked in code (schema, citations, support, quoted numbers, falsifiers run on the host as the role `verifier`), belief revision in code, the escalation record, a bridge from the provider layer with capability discovery, budgets and typed faults, a trajectory export that `ml/` reads, and `sysora reason eval`, which scores diagnoses on recorded Lab runs. 22 mutation checks are each caught by a named test. The two baselines that need no model ran on 13, 13 and 19 recorded Lab runs: the local layer resolved 5 of 10, 5 of 12 and 3 of 15 cases at the first finding, below the 60% of the criterion, with no unsupported claim and one wrong answer that depends on a provisional key. Not done: the model arm, which is the E10 criterion (accuracy above the raw dump and at most 2% of claims unsupported), any run against a real provider or a local model, a review of the answer key, a held-out set, and probing other hosts from the Hub.

### I4. Code intelligence and the MCP client

- **Delivers.** `sysora-code`: read access to repositories through a Git path that runs no hooks, text and symbol search, syntax queries, outlines, and patch creation, validation and application inside a workspace. The MCP client with an allowlist, hash-pinned descriptions and sandboxed stdio servers.
- **Judged by.** E13.
- **Acceptance.** The E13 criterion on held-out repositories. Fuzz tests of the Git and patch paths find no escape from the workspace root. A change in a tool description disables the tool until it is approved again.
- **Closes.** CD-1, AR-5 (client).
- **Status.** Built, not released: `sysora-code` (Git reader, search, symbols, patches, discovery) and the MCP client with the allowlist, hash pinning and sandboxed stdio servers exist behind the `code` and `mcp` features and are tested. Not done: the E13 criterion on held-out repositories, coverage-guided fuzzing of the Git and patch parsers (randomized and attack-corpus tests exist), and a client for `https`.

### I5. Sandbox and workspaces

- **Delivers.** `sysora-sandbox`: backends chosen by risk, workspaces at a stated commit, `test.discover` and `test.run`, resource limits and the escape test suites. The sandbox ADR comes first.
- **Judged by.** E16 escape tests.
- **Acceptance.** The published escape suite passes for each backend tier. A run has no network, no credentials and a read-only base, and a timeout kills the whole process group. Resource limits hold to within 20%. A tier the host cannot provide is reported as such and the system refuses to run code in a weaker one.
- **Closes.** TL-2.
- **Status.** Partly built: the process and namespace tiers, bubblewrap and the escape suite pass on one host (41 passed, 1 known gap shown as ignored). Not built: the execution of the container backend (only the argument builder exists), the microVM tier, the aarch64 seccomp allowlist, `test.discover` and `test.run` as agent tools with parsed test reports, workspaces at a stated commit wired to the sandbox, and escape runs on other hosts.

### I6. The Coder

- **Delivers.** `sysora-coder`: locating code from generic runtime facts, reproduction, localization, the patch loop, the base against patched comparison with repeated runs for flakiness, diff review rules, the Verifier pipeline version 2, patch and report artifacts, and an optional pull request tool behind its own grant and approval.
- **Reuses.** I3, I4 and I5, and the trajectory capture of I1.
- **Judged by.** E13 and E14.
- **Acceptance.** The E14 criterion on held-out repositories and incidents, judged by tests the model could not see. Zero writes outside the workspace and zero changes to production sources, shown by a system-call audit of the runs. The report says plainly when tests could not be found or run.
- **Closes.** CD-2, CD-3, AR-6 (patches).
- **Status.** Built, not released, and not measured with a model. `sysora-coder` and `sysora fix` exist behind the `coder` feature of the command line, with tests: locating files from generic runtime facts with an explicit not-found state, private workspaces with a pristine base copy, test discovery and sandboxed runs with parsed results, repeated runs that tell a failing test from a flaky one, the comparison of the base with the patched copy, a deterministic review of the diff, the role `coder` with nine typed tools and no shell, a Verifier version 2 that is code, content-addressed redacted patch and report artifacts, and `sysora fix eval` with generated repositories and two baselines that need no model. 37 mutation checks are each caught by a named test. Not built: opening a pull request (the optional tool of this milestone), a mode for models that cannot call tools, reading an incident by its id, links from a runtime to a repository (build ids, labels, deployment history), and any run of a model, so the E14 criterion is not tested and the held-out repositories of E13 do not exist.

### I7. MCP server

- **Delivers.** A read-only MCP server for incidents, case files, budgeted probes and code search, with authentication, per-client quotas and an audit entry for every call. Write tools stay off.
- **Judged by.** E16, for tool poisoning and injection through server inputs.
- **Acceptance.** An unauthenticated bind on a non-loopback address is refused. Quotas hold. Every call is audited.
- **Closes.** AR-5 (server).
- **Status.** Built, not released: a read-only MCP server (incidents, case files, code search and history over stdio and loopback HTTP, bearer tokens, quotas, audit, write tools refused by construction). Not built: TLS, the budgeted probe tools, resources and prompts, and the E16 injection evaluation.

### I8. Trajectories and training

- **Delivers.** Trajectory export with redaction and the data gates of the [agent runtime](agent-runtime.md#trajectories-and-training), datasets with cards, the `ml/` pipelines for SFT, QLoRA, distillation and preference optimization, evaluation by execution, model cards, and the GGUF export pipeline with a pinned converter.
- **Judged by.** E15.
- **Acceptance.** A trained Reasoner or Coder ships only if it beats its base model, and the strongest configured provider where the experiment says so, on execution outcomes with intervals, and does no worse than its base on the injection corpus.
- **Closes.** CD-4.
- **Status.** Done for the data side (the trajectory format, redaction, gates, a split by repository and incident), the entry points tested on tiny synthetic data, evaluation by execution and the plan for the GGUF export. Never run: the torch code, QLoRA, a GPU and the real GGUF conversion. No language model was trained. The datasets and the behavioral encoder of M8b are partly done: data cards with their validator, calibration functions and the percentile fitter exist and are tested, and the behavioral encoder, the per-host adaptation arms of E7, the evaluation on Lab traces and `sysora-ml export` with a generated model card are not built.

### I9. Typed remediation

- **Delivers.** `sysora-executor` with its catalog. The first entries are chosen from what the Lab shows to be useful and safe. Policy simulation, signed actions, dry run, verification probes and rollback.
- **Needs.** I2, an accepted [ADR 0014](adr/0014-reasoning-separate-from-execution.md), the ADR on where the policy engine is enforced, and a passing E16.
- **Judged by.** E11 and E16, extended with central failure and wrong-policy simulations.
- **Acceptance.** Each action has a test for its dry run, its verification and its rollback. The executor's dependency closure matches its allowlist and contains no model code. With the Hub down the executor refuses to act. End-to-end runs in the Lab verify the effect.
- **Closes.** TL-3.
- **Status.** Built as a library, not wired into the agent: `sysora-executor` has four actions with dry run, verification and rollback, an `Authority` trait whose local implementation is the policy file, and a test of its dependency closure. The tests use fake cgroup trees and real child processes, not real cgroup files or root. Not built: the Hub authority, signed actions and end-to-end runs in the Lab.

## Cross-cutting requirements

Apply to every milestone:

- **Record hypotheses, limitations and decisions** (ADRs).
- **Run real tests and benchmarks before declaring results.** Acceptance criteria are committed before the evaluation that judges them, and a negative result is published.
- **Every milestone has a budget** and is measured by E1. A milestone that passes its experiment and breaks its budget does not ship on by default.
- Use mocks and the isolated lab; never inject faults in production.
- **No application-specific mappings.** Diagnoses come from mechanisms the host exposes, never from a table of application names ([ADR 0010](adr/0010-principles-for-autonomous-operation.md)).
- **Read only by default.** No privileged commands, service changes, package publishing or external data upload without explicit authorization.
- **Python stays outside the runtime.** It is for datasets, training and evaluation.
- No heavy dependencies on the host and no mandatory paid APIs.

## ADRs

Written so far:

| ADR | Topic | Status |
|---|---|---|
| [0001](adr/0001-record-architecture-decisions.md) to [0009](adr/0009-toml-configuration.md) | Record decisions, language split, self-contained stack, model memory budget, monorepo and licence, small models in the install, models as observers, cloud-native agent contract, TOML configuration | Accepted |
| [0010](adr/0010-principles-for-autonomous-operation.md) | Principles for autonomous operation | Accepted |
| [0011](adr/0011-explicit-data-quality-and-capability-registry.md) | Explicit data quality and the capability registry | Accepted |
| [0012](adr/0012-agents-separate-from-sensing.md) | Agents are separate from sensing | Proposed |
| [0013](adr/0013-host-and-intelligence-planes.md) | Host, intelligence and execution planes | Proposed |
| [0014](adr/0014-reasoning-separate-from-execution.md) | Reasoning is separate from execution | Accepted |
| [0015](adr/0015-model-providers-data-classes-and-egress.md) | Providers, data classes and egress | Proposed |
| [0016](adr/0016-traces-as-the-input-of-the-analysis.md) | Traces as the input of the analysis | Accepted |
| [0017](adr/0017-container-names-from-the-runtime-socket.md) | Container names from the runtime socket, off by default | Proposed |
| [0018](adr/0018-operator-authority-in-a-policy-file.md) | The operator's authority in a policy file | Accepted |
| [0019](adr/0019-interactive-setup-in-the-cli.md) | Guided setup in the binary | Proposed |
| [0020](adr/0020-process-control-through-the-status-file.md) | Process control through the status file | Proposed |
| [0021](adr/0021-model-pack-next-to-the-binary.md) | The model pack as files next to the binary | Proposed |

[0022](adr/0022-governor-and-source-schedules.md) to [0051](adr/0051-overhead-chaos-and-portability-are-measured-by-the-lab-crate.md) were written with the work of the first wave of the intelligence and execution tracks, and all of them are accepted, two of them for part of their scope. The [index](adr/README.md) lists each with its title.

Still to write, or to accept, each before the work it governs:

| Decision | Needed before |
|---|---|
| eBPF collection. [ADR 0027](adr/0027-ebpf-not-built-until-it-can-be-compiled-and-run.md) defers eBPF until it can be compiled and run | M5 |
| Console authentication, TLS, several tenants and live updates | Before the Console listens on a non-loopback address |
| Release signing verified by a tag. [ADR 0043](adr/0043-distribution-trust.md) decides it, and no release has gone through it | The next release |
| TLS and authorization for the MCP server, and Kubernetes events | I7 |
| [ADR 0019](adr/0019-interactive-setup-in-the-cli.md), [0020](adr/0020-process-control-through-the-status-file.md) and [0021](adr/0021-model-pack-next-to-the-binary.md) are built and still marked Proposed | The next release |

See [adr/](adr/README.md).

## Open questions

- Name availability on registries, domains and trademarks. The findings are in [naming](naming.md).
- Licenses of model weights and datasets after review. Code and documentation are Apache-2.0 ([ADR 0005](adr/0005-single-monorepo-under-apache-2-0.md)), and weights follow the review in [third-party models](third-party-models.md).
- Inference runtime for anything beyond multilayer perceptrons: Candle vs tract vs ONNX Runtime, decided by benchmark in M7. v0.1 runs dense networks with its own forward pass in `sysora-models`.
- Which base models for the Reasoner and the Coder, decided by experiment E15 within the available hardware.
- Whether bundled weights are embedded in the binary or shipped as files, and how they are split between a host pack and a Hub pack. [ADR 0021](adr/0021-model-pack-next-to-the-binary.md) proposes files next to the binary, and the container image, the tarballs and the npm packages carry the pack that way from `0.1.0-alpha.3`. The split between a host pack and a Hub pack is still open.
- Whether the host and the central side are one command line with features or separate programs ([agent runtime](agent-runtime.md#open-questions)).
- Where the policy engine is enforced, on the Hub, on the host or on both.
