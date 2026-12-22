# Resource budgets

> Targets. Every figure on this page is an initial target to validate by measurement, never a guarantee. The ones that already exist as limits in the code are marked as limits. A budget is the contract between components: a component that spends more than its budget is to be degraded by the governor, and a change that raises a budget needs a measurement and an ADR. Each figure is revisited after the first measurement on reference hardware ([experiment E1](research-plan.md#e1-overhead-and-budget-enforcement)).
>
> Status. The governor is Conceptual: v0.1 has none, and nothing degrades an agent that spends more than a budget. What exists is the limits in the code, which this page marks, and the ceilings that the supervisor sets: `MemoryMax=256M` and `TasksMax=64` in the systemd unit, and a memory limit of 256Mi in the DaemonSet. CI runs no footprint test and no benchmark, and the nightly workflow runs only the robustness test of the collectors. `scripts/footprint.sh`, started by hand with `make footprint`, measures the CPU and the memory of a binary, and the timing test `recorder_cost` is ignored unless it is asked for. Every part of this page that is not a limit in the code or a measurement is Conceptual.

## The envelope

The outer limits come from [Observability](observability.md#initial-targets-to-validate-not-guarantees) and [ADR 0004](adr/0004-host-model-memory-budget.md). The autonomy plan does not widen them. It divides them.

| Resource | Envelope | Source |
|---|---|---|
| Agent resident memory, without models | At most 100 MiB | Observability targets |
| Host models, resident | At most 100 MB, configurable with `models.memory_budget_mb` | ADR 0004 |
| CPU | At most 1% of one core on average | Observability targets |
| Application latency | p95 increase below 1% | Observability targets |
| Hosts | 2 GB and 4 GB machines | Direction of 2026-12-11 |

The agent today, from the [probe pool measurement](observability.md#the-probe-pool): 6.1 MiB to 6.3 MiB resident and 0.03% to 0.04% of a core at the 10 s default interval, and 6.0 MiB to 6.4 MiB and 0.35% to 0.38% at 1 s, with 10 threads on a host with 8 mounts, which are the two of the agent and one for each mount that is probed. v0.1 measured 4.9 MiB and 0.03% at 10 s, and 5.1 MiB and 0.30% to 0.32% at 1 s, in the same runs. That is on a 19 GiB development machine with no workload, so it says nothing yet about a 2 GB host. The release binary is 4.5 MB (4,479,288 bytes) for the glibc release build, against 3.0 MB for v0.1. The threads are listed in [Observability](observability.md#performance-and-isolation).

## Memory allocation

Each component below is to have a cap that its own data structure enforces. In v0.1 only the raw tier of the series store has one in the code, and the runtime row rests on a measurement. The other rows are Conceptual caps: nothing enforces them, and some of the components do not exist yet. The sum stays under the envelope with headroom.

| Component | Cap | Basis |
|---|---|---|
| Runtime, binary, parsers, configuration | 8 MiB | Measured 5.8 MiB at the 10 s default in the current build and 4.9 MiB to 5.1 MiB at v0.1, with room for the new sources |
| Series store, raw tier | 22.5 MiB | Limit in the code: 4096 series × 360 points × 16 bytes |
| Series store, long-horizon tiers | 6 MiB | About 64 series × (1,440 one-minute + 4,032 five-minute points) × 16 bytes = 5.3 MiB |
| Process table and cgroup tree, working set | 8 MiB | Estimate. Bounded by the Top-K and the cgroup caps below |
| Entity registry and knowledge graph | 24 MiB | Estimate. Up to 20,000 nodes and 100,000 edges, at about 150 bytes a node and 100 bytes an edge |
| Event queues and spool, in memory | 8 MiB | Bounded queues with a drop policy |
| Agent runtime: blackboard and investigations | 8 MiB | Estimate |
| Feature buffers and inference scratch | 8 MiB | Weights are not counted here, they are in the ADR 0004 budget |
| **Total** | **92.5 MiB** | Leaves 7.5 MiB under the envelope |

The bases marked as estimates are the ones to check first. If a measurement exceeds a cap, the data structure shrinks or the milestone that adds it is not accepted.

## CPU allocation

Conceptual. These shares are a plan: nothing in the code measures or enforces them by layer, and investigations and tools do not exist. They add up to the 1% envelope, averaged over ten minutes.

| Layer | Share of one core | Includes |
|---|---|---|
| Perception | 0.4% | Polled collectors, event sources, process and cgroup scans |
| Representation | 0.2% | Series ingest, rollups, graph updates, feature extraction |
| Cognition | 0.2% | Evaluators and model inference |
| Agency | 0.1% averaged, with bursts | Investigations and tools |
| Headroom | 0.1% | |

Investigations are bursts, so they also carry a hard cap. One tool call may use at most 250 ms of CPU. One investigation may use at most 2 s of CPU in total and run for at most 60 s. At most two investigations run at once. An investigation never raises the agent above 10% of one core.

## Cost classes of a source

Conceptual, planned for [M1](roadmap.md#m1-governor-schedules-and-bounded-flow). No source declares a cost class in v0.1: every collector runs on the one schedule of `agent.interval`, whatever it costs. In the design every source declares a cost class, and the governor plans cadence with it. The classes are measured, not assumed. The two measurements below were taken once, on the development machine, with Python reading files, so they are an upper bound for syscall cost and only an illustration of the spread.

| Class | Cost of one read | Example |
|---|---|---|
| C0 | Under 50 µs | `/proc/meminfo`, `/proc/pressure/*`, `/proc/loadavg` |
| C1 | Under 1 ms | `/proc/<pid>/stat` for one process: about 10 µs here, 4.9 ms for all 461 processes |
| C2 | Under 10 ms | A cgroup directory with its `cpu.stat`, `memory.stat` and `io.stat` |
| C3 | 10 ms or more, or takes a kernel lock | `/proc/<pid>/smaps_rollup`: about 2.2 ms per process here, 493 ms for 226 readable processes |

The spread is the argument for cost-aware collection. A full pass over `stat` is cheap enough to run every round on a laptop, and at 10 µs a process it would cost at most about 0.5% of a core every 10 s at 5,000 processes. Per-process memory detail from `smaps_rollup` is two hundred times dearer per process, so it belongs to the few processes an investigation is already looking at. The real numbers come from the Rust benchmarks in experiment E1.

## Cadence

Conceptual, except the rows marked v0.1. The v0.1 agent runs every collector on the one schedule of `agent.interval`, and no source has a cadence, a floor or a ceiling of its own. The values below are starting values, to be replaced by the results of experiments E3 and E4. In the design a source also has a floor and a ceiling that the governor may not cross.

| Source | Starting cadence | Notes |
|---|---|---|
| Memory, load, CPU, pressure, vmstat | 10 s (v0.1) | Class C0 |
| Disk, network, TCP | 10 s (v0.1) | Class C0 or C1 |
| Filesystem capacity | 30 s | Needs a per-call deadline, see [S2](gap-analysis.md#scheduling-and-resource-control) |
| Process table pass | 30 s, adaptive | Class C1 per process, bounded by a cap on processes read |
| Process detail, top consumers only | 30 s, adaptive | At most 16 entities |
| Cgroup tree walk | 60 s | Tracked cgroups at 10 s |
| Kernel log, lifecycle, pressure triggers | Event-driven | A wakeup only when something happens |

## Disk, network and records

| Item | Budget | Notes |
|---|---|---|
| Record file sink | 64 MiB per file, 3 rotated | Limit in the code: up to about 256 MiB including the active file. There is no free-space guard, and a failed write is counted in `agent.sink_errors_total` |
| Series recorder for training data | Off by default. 64 MiB per file with 3 rotated, about 256 MiB, when on | Limit in the code, the defaults of `recorder.max_bytes` and `recorder.keep`. Needed by experiment E0 and the training pipeline |
| Network | None by default | The agent is local first. A Hub link has a target of 5 KiB/s average and 64 KiB/s in bursts |
| OpenTelemetry export | Off unless configured | Conceptual: v0.1 has no export. Optional integration, never required |

## Bounded cardinality

A series limit that fills first come, first served protects memory and nothing else. Each metric and each source gets its own cap, and an overflow has a defined outcome.

v0.1 has only that kind of limit. `store.max_series` is one global cap, beyond which a sample for a new series is dropped and counted in `agent.samples_rejected_total`, and each collector caps the mounts, devices, interfaces or cgroups it measures. The mechanisms in the table are Conceptual.

| Mechanism | Rule |
|---|---|
| Per-metric series cap | A metric cannot take more than its cap, so one noisy label set cannot starve the rest |
| Per-source cap | A source has a total cap across its metrics |
| Top-K attribution | Per-process series exist for the K top consumers of each resource only, with hysteresis so that an entity does not enter and leave every round. Everything else folds into one `other` aggregate |
| Entity caps | Nodes, edges and entities per kind are capped. Short-lived processes fold into a per-parent summary node |
| Overflow | One of three outcomes per metric: drop, fold into `other`, or keep the top K. Each is counted, never silent |

## The governor

Conceptual, planned for [M1](roadmap.md#m1-governor-schedules-and-bounded-flow). No governor exists in v0.1: nothing in the code watches the budgets, moves the agent between levels or makes it exit when memory is over a cap. An agent that is over a budget keeps running as it is, and what guards it is the limits in the code and the ceilings of its supervisor. What the agent does today is report its own use as series, `agent.memory_rss_bytes`, `agent.cpu_percent` and `agent.tick_duration_seconds`, and the default rules `agent.memory`, `agent.cpu` and `agent.slow_rounds` raise a finding when one of them passes a fixed threshold. The rest of this section is the design.

The governor watches the agent's own use of each budget and the queue depths, and it moves the agent through levels. Every move is a record and a status field, so degradation is observable.

| Level | When | What changes |
|---|---|---|
| Normal | All budgets within 80% | Configured cadences |
| Conserve | CPU or memory above 80% of budget for three windows, or a queue above half full | Optional sources slow to two or four times their cadence. New investigations wait |
| Minimal | Above budget for three more windows | Optional sources stop. Models stop and the statistical evaluators remain. Tools stop. Long-horizon tiers are dropped |
| Safe | A hard cap reached | Only the essential collectors and a heartbeat run. If memory is still over the cap the agent exits cleanly, with the reason in its status file, so that its supervisor restarts it |

The levels return one step at a time, with hysteresis. When the host itself is under heavy pressure the governor sheds sources that are heavy for the host first, and it keeps the cheap essential signals and the event-driven ones, because a host in trouble is the one that most needs data.

## How a budget is measured

| Budget | Measurement | In v0.1 |
|---|---|---|
| CPU by component | Thread CPU time around each collect, evaluate and tool call, kept as an exponential average | Conceptual. The agent reports its whole process as `agent.cpu_percent` and the duration of the last round as `agent.tick_duration_seconds`. The status file holds the duration of the last run of each collector and of each observer |
| Memory | Declared capacities of the bounded structures, checked against the resident size from `/proc/self/statm` | The resident size is `agent.memory_rss_bytes`. Nothing compares it with the declared capacities. The default rule `agent.memory` uses fixed thresholds of 150 and 250 MiB |
| Queues | Depth and drop counters, exposed as series | Conceptual. There are no queues. The samples that the store refuses and the failed deliveries to sinks are counted in `agent.samples_rejected_total` and `agent.sink_errors_total` |
| Inference | Latency and count per model, exposed as series | Conceptual. A model publishes `model.score`. The status file holds the runs and the last duration of each model observer, and no series does |

The design is that the agent reports all of these about itself as series, so the budgets can be checked on a running host without extra tooling.

Partly built. The plan is that CI keeps a footprint test with fixed thresholds, and that a nightly benchmark on the reference hosts fails a change that raises a measured cost by more than 10% without an update to this page. CI runs no footprint test. `.github/workflows/bench.yml` runs weekly and on demand: it builds the agent of the base and of the head, measures both with `sysora-lab overhead` on a hosted runner, and fails when `compare-cost` finds a cost that is more than 10% higher with separated intervals. The workflow has not run on GitHub. **Verify.** It runs on a hosted runner and not on the reference hosts, and it does not compare with this page. The nightly workflow runs the robustness test of the collectors and the chaos and snapshot tests of `sysora-lab`. The footprint is measured by hand with `scripts/footprint.sh`, or `make footprint`, see [Observability](observability.md#first-measurement), and the ignored test `recorder_cost` times the recorder, see [Recording and replay](recording.md#what-it-costs).

## Reference hosts

Conceptual. This is the plan, and the repository holds no result for these hosts. Benchmarks use the same small set of hosts, so numbers can be compared across milestones.

| Name | Shape |
|---|---|
| R2 | x86_64, 2 vCPU, 2 GiB |
| R4 | x86_64, 4 vCPU, 4 GiB |
| A4 | aarch64, 2 vCPU, 4 GiB |

On the development machine, R2 and R4 are approximated with virtual machines or with cgroup limits, and the results state which. A figure measured on an approximation is not reported as a figure for a real host of that size.
