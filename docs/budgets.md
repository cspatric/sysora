# Resource budgets

> A budget is the contract between components: a component that spends more than its budget is degraded by the governor, and a change that raises a budget needs a measurement and an ADR. Every figure on this page is one of three things, and says which: a limit in the code, a measurement, or a target. A target is an initial figure to validate by measurement and never a guarantee. Each is revisited after the first measurement on reference hardware ([experiment E1](research-plan.md#e1-overhead-and-budget-enforcement)).
>
> Status. Implemented and tested in [M1](roadmap.md#m1-governor-schedules-and-bounded-flow): the cost classes of the sources, a cadence per source, the governor with its four levels, the bounded queue of each sink, and the agent's measurement of itself as series. See [ADR 0022](adr/0022-governor-and-source-schedules.md). Still targets: the shares per layer, the structures that do not exist yet (the knowledge graph, investigations, tools), and every figure that is marked as an estimate. No result exists for a reference host, so every measurement here comes from one development machine and says so.

## The envelope

The outer limits come from [Observability](observability.md#initial-targets-to-validate-not-guarantees) and [ADR 0004](adr/0004-host-model-memory-budget.md). The autonomy plan does not widen them. It divides them. The `[budget]` table of the configuration carries the envelope as its defaults, see [Configuration](configuration.md#budget).

| Resource | Envelope | Source |
|---|---|---|
| Agent resident memory, without models | At most 100 MiB | Observability targets, `budget.memory_mb` |
| Host models, resident | At most 100 MB, configurable with `models.memory_budget_mb` | ADR 0004. The loaded models add their size to the memory budget of the governor |
| CPU | At most 1% of one core on average | Observability targets, `budget.cpu_percent` |
| Application latency | p95 increase below 1% | Observability targets |
| Hosts | 2 GB and 4 GB machines | Direction of 2026-12-11 |

The agent measured before the governor and the sink threads existed, from the [probe pool measurement](observability.md#the-probe-pool): 6.1 MiB to 6.3 MiB resident and 0.03% to 0.04% of a core at the 10 s default interval, and 6.0 MiB to 6.4 MiB and 0.35% to 0.38% at 1 s, with 10 threads on a host with 8 mounts. That is on a 19 GiB development machine with no workload, so it says nothing yet about a 2 GB host. The release binary was 4.5 MB (4,479,288 bytes) for the glibc release build. The threads are listed in [Observability](observability.md#performance-and-isolation). The governor adds one thread for each sink.

## Memory allocation

Each structure below has a cap that its own code enforces, or is marked as an estimate. The sum stays under the envelope with headroom.

| Component | Cap | Status | Basis |
|---|---|---|---|
| Runtime, binary, parsers, configuration | 8 MiB | Measured | 5.8 MiB at the 10 s default and 4.9 MiB to 5.1 MiB at v0.1, with room for the new sources |
| Series store, raw tier | 22.5 MiB | Limit in the code | `store.max_series` × `store.capacity_per_series` × 16 bytes, which is 4096 × 360 × 16 at the defaults |
| Series store, long-horizon tiers | 6 MiB | Target | Not wired into the agent yet. The library has the tiers, see [Event engine](../crates/event-engine/README.md) |
| Process table and cgroup tree, working set | 8 MiB | Estimate | Bounded by the Top-K and the caps below |
| Entity registry and knowledge graph | 24 MiB | Estimate | Does not exist yet. Up to 20,000 nodes and 100,000 edges, at about 150 bytes a node and 100 bytes an edge |
| Sink queues, in memory | 8 MiB | Limit in the code | `flow.sink_queue_records` records for each sink, 1,024 by default. A record is estimated at 4 KiB, so one sink holds at most 4 MiB, and the example configuration with two sinks 8 MiB |
| Agent runtime: blackboard and investigations | 8 MiB | Estimate | Does not exist yet |
| Feature buffers and inference scratch | 8 MiB | Estimate | Weights are not counted here, they are in the ADR 0004 budget |
| **Total** | **92.5 MiB** | | Leaves 7.5 MiB under the envelope |

The bases marked as estimates are the ones to check first. If a measurement exceeds a cap, the data structure shrinks or the milestone that adds it is not accepted. The queue estimate counts records, not bytes: a record is a finding or an incident, whose size depends on its evidence, and 4 KiB is a round figure that is larger than the records the tests produce.

## CPU allocation

These shares are a plan. The agent measures the CPU of each stage of a round and of its sink threads and publishes them, see [How a budget is measured](#how-a-budget-is-measured), and the governor enforces the budget of the whole process. Nothing enforces the shares per layer, and investigations and tools do not exist. The shares add up to the 1% envelope, averaged over ten minutes.

| Layer | Share of one core | Includes |
|---|---|---|
| Perception | 0.4% | Polled collectors, event sources, process and cgroup scans |
| Representation | 0.2% | Series ingest, rollups, graph updates, feature extraction |
| Cognition | 0.2% | Evaluators and model inference |
| Agency | 0.1% averaged, with bursts | Investigations and tools |
| Headroom | 0.1% | |

Investigations are bursts, so they also carry a hard cap. One tool call may use at most 250 ms of CPU. One investigation may use at most 2 s of CPU in total and run for at most 60 s. At most two investigations run at once. An investigation never raises the agent above 10% of one core. These caps are targets: the governor only says whether investigations and tools are allowed at a level, see [The governor](#the-governor).

## Cost classes of a source

Every collector declares a cost class, and the schedule and the governor work with it. The classes are measured, not assumed. The two measurements below were taken once, on the development machine, with Python reading files, so they are an upper bound for syscall cost and only an illustration of the spread.

| Class | Cost of one read | Example | Collectors |
|---|---|---|---|
| C0 | Under 50 µs | `/proc/meminfo`, `/proc/pressure/*`, `/proc/loadavg` | `memory`, `vmstat`, `pressure`, `load`, `uptime`, `cpu` |
| C1 | Under 1 ms | `/proc/<pid>/stat` for one process: about 10 µs here, 4.9 ms for all 461 processes | `disk`, `network`, `tcp`, `limits`, `process` |
| C2 | Under 10 ms | A cgroup directory with its `cpu.stat`, `memory.stat` and `io.stat` | `filesystem`, `cgroup` |
| C3 | 10 ms or more, or takes a kernel lock | `/proc/<pid>/smaps_rollup`: about 2.2 ms per process here, 493 ms for 226 readable processes | None yet |

C0 is the essential class: it is the basic health picture and it is the only class that runs at every level. C2 and C3 are the optional classes, the first to slow down. A collector that is not a built-in kind is C1 unless its author classifies it. The spread is the argument for cost-aware collection. Per-process memory detail from `smaps_rollup` is two hundred times dearer per process than `stat`, so it belongs to the few processes an investigation is already looking at.

## Cadence

Each source runs every `n` rounds, where `n` is its multiple of `agent.interval`. With no `[schedule]` table every source has `n = 1`, which is the schedule of v0.1: a regression test compares the plan and the series of the default configuration with the ones of an agent without a governor. A class or a collector can have a multiple, a floor and a ceiling, and nothing, the governor included, moves the multiple outside them. The defaults of the floor and the ceiling are in [Configuration](configuration.md#schedule).

| Class | Multiple | Floor | Ceiling |
|---|---|---|---|
| C0 | 1 | 1 | 1 |
| C1 | 1 | 1 | 2 |
| C2 | 1 | 1 | 4 |
| C3 | 1 | 1 | 8 |

A source that waits for its period leaves its series without a new point, and the store keeps the series fresh for the period that the schedule declared, so a source that runs every 6 rounds is not reported as stale between its runs. The planner tells the store that period for each owner. A source that the governor paused is never presented as a zero: the collection report, the status file and the series `agent.sources_paused` name it.

The kernel log, the lifecycle events and the pressure triggers are event sources and have no cadence. `CollectorSet::request` and `Agent::request_collection` make one source run in the next round whatever its period, which is the seam for an event that wants fresh data.

## Disk, network and records

| Item | Budget | Notes |
|---|---|---|
| Record file sink | 64 MiB per file, 3 rotated | Limit in the code: up to about 256 MiB including the active file. There is no free-space guard, and a failed write is counted in `agent.sink_errors_total` |
| Series recorder for training data | Off by default. 64 MiB per file with 3 rotated, about 256 MiB, when on | Limit in the code, the defaults of `recorder.max_bytes` and `recorder.keep`. Needed by experiment E0 and the training pipeline |
| Network | None by default | The agent is local first. A Hub link has a target of 5 KiB/s average and 64 KiB/s in bursts |
| OpenTelemetry export | Off unless configured | Conceptual: v0.1 has no export. Optional integration, never required |

## Bounded cardinality

A series limit that fills first come, first served protects memory and nothing else. Each source gets its own cap, and an overflow has a defined outcome.

| Mechanism | Rule | Status |
|---|---|---|
| Global series cap | `store.max_series`. A sample for a new series beyond it is dropped and counted in `agent.samples_rejected_total` | Limit in the code |
| Per-source cap | Each collector caps the mounts, devices, interfaces or cgroups it measures. The items it leaves out are counted in every round, in `agent.caps_hit_total` and in the status file | Limit in the code |
| Per-owner quota | An owner is a collector, or the agent's own vitals, or the observers. A quota bounds the series of one owner, so one noisy owner cannot starve the rest | Library only, see [Event engine](../crates/event-engine/README.md) |
| Top-K attribution | Per-process series exist for the K top consumers of each resource only, with hysteresis so that an entity does not enter and leave every round. Everything else folds into one `other` aggregate | Target |
| Entity caps | Nodes, edges and entities per kind are capped. Short-lived processes fold into a per-parent summary node | Target |
| Overflow | One of three outcomes per metric: drop, fold into `other`, or keep the top K. Each is counted, never silent | Drop is implemented, the other two are targets |

## Bounded flow

Every sink has a bounded queue and a worker thread of its own, so a slow sink cannot hold back a round and nothing between the round and a sink can grow without limit.

| Item | Rule |
|---|---|
| Queue length | `flow.sink_queue_records` records for each sink, 1,024 by default and at most 16,384 |
| When it is full | `flow.drop` says which record is lost: the oldest in the queue (the default) or the new one. Each lost record is counted in `agent.sink_dropped_total{sink}`, in the cap `flow.sink_queue_records` of `agent.caps_hit_total` and in the `flow` section of the status file |
| Waiting | A round hands its records to every queue and then waits at most `flow.settle` (250 ms by default) for the sinks that were idle when the round began, so that a healthy sink has the records of a round when `tick` returns. A sink that is still busy is not waited for, so a stuck sink costs one wait, once, and never stalls the rounds after it |
| A failing sink | A failed batch is counted in `agent.sink_errors_total` and the status file, a panic in a sink counts as a failed batch, and the worker goes on with the next batch |
| Stopping | `flow.flush_timeout` (2 s by default) bounds the wait for the queues to drain. A sink that does not finish is given up, and the records it still held are counted as abandoned |

The status file lists, for each sink, the records waiting, the capacity, the highest depth seen, and the records enqueued, delivered, dropped and abandoned, the failed batches and the latency of the last batch. The fullest queue is an input of the governor. A test with a sink that never answers checks that forty rounds finish, that the queue stays at its limit and that the drops are counted.

## The governor

The governor is on by default and `budget.governor = false` turns it off. It watches the agent's own use of each budget and the fill of the sink queues, and it moves the agent through four levels. Every move is a record and a status field, so degradation is observable.

What it measures, once per round: the CPU time of the process from `/proc/self/stat` over the time between rounds, the resident memory from `/proc/self/statm`, the duration of the round, and the fullest sink queue. Rounds are grouped into windows of `budget.window` (60 s by default, at least three rounds), and each window gets one verdict from the highest ratio of use over budget among CPU, memory and round duration, and from the queues:

| Verdict | A window is |
|---|---|
| Calm | Under `recover_below` (0.6) of every budget, and every queue under half of `queue_fill` |
| Steady | Between calm and warm |
| Warm | Above `degrade_above` (0.8) of a budget, or a queue fuller than `queue_fill` (0.5) |
| Over | Above 1.0 of a budget |
| Hard | At or above `hard_cap` (1.5) of a budget |

The budgets are `cpu_percent` (1.0), `memory_mb` (100 plus the size of the loaded models), `round_share` (0.5, the share of `agent.interval` that a round may take) and the queue fill.

| Level | The agent enters it when | What changes |
|---|---|---|
| Normal | It starts, or it has recovered | Configured cadences. Models run. Tools and investigations are allowed |
| Conserve | Three warm windows in a row | C2 and C3 sources slow to two and four times their cadence. New investigations wait |
| Minimal | Three over windows in a row while conserving | C2 and C3 sources stop and C1 sources slow to twice their cadence. The model observers stop and the statistical evaluators remain. Tools stop. Long-horizon tiers stop |
| Safe | One hard window, at any level | Only the C0 sources run. Every other change of Minimal holds. The round, the evaluators and the status file continue, which is the heartbeat. If the memory is still at the hard cap after three windows in Safe, the agent exits cleanly with the reason in its status file, so that its supervisor restarts it |

A multiple never leaves the ceiling of the source. The levels return one step at a time, with hysteresis: a level is left after `windows_to_recover` calm windows in a row (three by default). A fall within ten windows of a recovery doubles the calm windows that the next recovery needs, up to eight times the setting, and a fall twenty windows or more after a recovery resets that penalty. So an agent whose load sits at the edge of a budget does not flap between two levels.

What is not built: the governor does not look at the host's own pressure, so when the host is under heavy pressure it does not yet shed the sources that are heavy for the host first. It exposes `Level::allows_tools` and `Level::allows_investigations` for the agent runtime and the investigations, and neither exists yet, so these two answers have no effect today. [Handoff](adr/0022-governor-and-source-schedules.md#consequences) lists them as the seam.

### Level changes

Every change of level is logged by the agent and becomes a finding with the observer `governor`, the rule `agent.governor_level` and the domain `agent`. It carries the new and the previous level, the ratios of the window it was decided on and the reason as a sentence. The sentence has the form "The agent moved from the normal level to the conserve level: cpu stayed above 80% of its budget for 3 windows of 6 rounds", followed by the figures of the last window: the CPU against its budget, the memory against its budget, the mean round against its limit and the fullest queue. Leaving the normal level raises the finding, a move between degraded levels updates it, and returning to normal clears it. The severity is `warning` for conserve and minimal and `critical` for safe, and an agent incident opens for it like for any other agent finding.

The same state is in the series `agent.governor_level` and `agent.governor_transitions_total`, in the `governor` section of the status file, and in the `schedule` section, which lists each source with its class, its multiple and its pause. A paused source says who paused it and why, for example `paused by governor: the minimal level pauses C2 sources`.

If the agent cannot read `/proc/self`, it cannot measure its own CPU and memory. It then governs on the round duration and the queues, the status file says which measurements are missing, and `agent.budget_ratio` has no value for them. It never reports them as zero.

## How a budget is measured

| Budget | Measurement | Series |
|---|---|---|
| CPU of the process | `utime` and `stime` from `/proc/self/stat` over the time between rounds, summed over a window | `agent.cpu_percent` and `agent.budget_ratio{resource="cpu"}` |
| CPU by component | Thread CPU time around each stage of a round (collect, store, evaluate, deliver, status) and of each sink thread, as an exponential average that gives the newest round a weight of 0.2 | `agent.component_cpu_percent{component}` and `agent.stage_duration_seconds{stage}` |
| Memory | The resident size from `/proc/self/statm`, against `budget.memory_mb` plus the loaded models | `agent.memory_rss_bytes` and `agent.budget_ratio{resource="memory"}` |
| Queues | Depth, drops and the latency of the last batch of each sink | `agent.sink_queue_depth{sink}`, `agent.sink_dropped_total{sink}` and `agent.sink_latency_seconds{sink}` |
| Inference | The count and the latency of each model, taken from its observer | `agent.model_inferences_total{model}` and `agent.model_latency_seconds{model}` |
| Caps | The items that each cap refused or left out, in every round | `agent.caps_hit_total{cap}` |

All of these are ordinary series of the store, so the budgets can be checked on a running host without extra tooling, and a rule can watch them. They are listed in [Observability](observability.md#governor-and-budgets). The status file carries the same numbers with their limits, and [`sysora status`](cli.md#status) and [`sysora doctor`](cli.md#doctor) show them.

The sum of the capacities that are declared, as in the memory table above, is compared with the resident size only by a person: nothing in the agent does it. CI runs no footprint test yet, and the nightly workflow runs only the robustness test of the collectors. The footprint is measured by hand with `scripts/footprint.sh`, or `make footprint`, see [Observability](observability.md#first-measurement), and the ignored test `recorder_cost` times the recorder, see [Recording and replay](recording.md#what-it-costs).

## Reference hosts

This is the plan, and the repository holds no result for these hosts. Benchmarks use the same small set of hosts, so numbers can be compared across milestones.

| Name | Shape |
|---|---|
| R2 | x86_64, 2 vCPU, 2 GiB |
| R4 | x86_64, 4 vCPU, 4 GiB |
| A4 | aarch64, 2 vCPU, 4 GiB |

On the development machine, R2 and R4 are approximated with virtual machines or with cgroup limits, and the results state which. A figure measured on an approximation is not reported as a figure for a real host of that size.
