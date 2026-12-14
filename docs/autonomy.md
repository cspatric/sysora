# Autonomy architecture

> Proposal. Nothing on this page is implemented, and every capability on it is subject to the experiments in the [research plan](research-plan.md). A capability that fails its acceptance criteria is dropped or kept off by default, not shipped. The v0.1 agent is the sensing and evaluation base that this design builds on. The [gap analysis](gap-analysis.md) lists what that base lacks and the [roadmap](roadmap.md) orders the work.

## Why the architecture changes

The v0.1 agent senses well for its size and then stops at a threshold. Collectors feed a bounded store, evaluators raise findings, and findings group into incidents. Everything above that line was designed around a central language model doing the thinking. Two limits follow from that.

1. The agent can say that a number crossed a line. It cannot decide what else to look at, so every incident reaches the Reasoner with the evidence the fixed collectors happened to gather.
2. Knowledge about what is running has to be written down by a person. That does not work on an environment the agent has never seen.

The direction is an agent that perceives the host generically, builds its own picture of it, decides which additional evidence is worth its cost, and asks the central model only when it cannot settle a case locally. The measure of success is how well it understands and investigates an unfamiliar environment for how little it spends, and not how many metrics it collects.

## Invariants

These ten principles are [ADR 0010](adr/0010-principles-for-autonomous-operation.md). Each one is to have a mechanism that enforces it and a test that fails when it is broken. The mechanisms below are the design, and most of them do not exist yet.

| # | Principle | How it is enforced |
|---|---|---|
| 1 | **Generic perception.** The core reads kernel interfaces only. Knowledge of named applications is an optional enrichment | The core crates may not depend on any enrichment crate, checked by a dependency test. A review checklist item rejects application names, ports and framework conventions in the core. The held-out benchmark hides workload names from the agent |
| 2 | **Open world.** Not observed is not absent | Graph edges and entity attributes have an explicit `unknown` state. An investigation always keeps a non-zero belief in "undetermined" |
| 3 | **Provenance.** Every fact has a source, a time and a method | Facts are created through constructors that require a provenance value. Findings cite evidence identifiers, and a verifier rejects a record whose citation does not resolve |
| 4 | **Explicit data quality.** Missing, unsupported, denied, stale and insufficient are states, never defaults | The capability registry and series states of [ADR 0011](adr/0011-explicit-data-quality-and-capability-registry.md). A test per evaluator and per state |
| 5 | **Sensing is not agency.** Collectors and evaluators are not agents | The crate boundary of [ADR 0012](adr/0012-agents-separate-from-sensing.md). Agents depend on the store, graph and tools, never on collectors |
| 6 | **Bounded everything.** Each budget is enforced where it is spent | Bounded structures with declared capacities, the governor of the [budgets](budgets.md#the-governor), and a footprint test in CI. Neither the governor nor the CI test exists yet |
| 7 | **Least privilege, read-only by default.** Typed tools only | A tool declares capabilities, cost and risk. There is no process execution in the agent, checked by a test that traces system calls |
| 8 | **Local first, language model last.** Escalate with a case file | An escalation counter and a budget on Reasoner calls. The case file is a typed structure, not free text |
| 9 | **No fabricated output.** No unsupported metric, prediction or probability | A model output is a probability only if its manifest carries calibration evidence. Forecasts below their minimum history return `Insufficient` |
| 10 | **Python offline only.** OpenTelemetry optional | Python lives under `ml/`, `lab/` and `benchmarks/`. The agent has no Python dependency and no OpenTelemetry dependency |

## What is an agent

The v0.1 documents call the trained detectors micro-agents. Under the direction they are not agents, and the word is reserved.

| Term | What it is | Examples | Agent? |
|---|---|---|---|
| Source | Reads an operating system interface and emits observations. Passive | The collectors of v0.1, event sources | No |
| Evaluator | Maps observations to findings with fixed logic or a fixed model. No goal, no action | Threshold, forecast, anomaly and shift observers, the model observer | No |
| Model | A trained function over a feature window | The Nano models | No |
| Tool | A typed, bounded, read-only action | Reading the detail of one cgroup | No |
| Agent | Has a goal, beliefs, shared memory, a decision policy, bounded actions and a budget | Sentinel, investigator, cartographer | Yes |
| Reasoner | The central language model, asked on escalation | | No, it is not local |

## Layers

```mermaid
flowchart TB
  subgraph PERCEPTION["Perception"]
    SRC["Polled sources<br/>procfs, sysfs, cgroup v2"]
    EVT["Event sources<br/>PSI triggers, inotify, netlink, kmsg"]
    CAP["Capability registry"]
  end
  subgraph REPRESENTATION["Representation"]
    STORE["Multi-resolution series store"]
    GRAPH["Entity registry and<br/>temporal knowledge graph"]
    FEAT["Feature extraction"]
  end
  subgraph COGNITION["Cognition"]
    EVAL["Evaluators<br/>threshold, forecast, anomaly, shift"]
    MODELS["Compact models<br/>encoder, anomaly, predictor"]
    AGENTS["Agents<br/>sentinel, investigator, cartographer"]
  end
  subgraph AGENCY["Agency"]
    TOOLS["Typed tools and probes"]
    CASE["Case file builder"]
  end
  SRC --> STORE
  EVT --> STORE
  SRC --> GRAPH
  EVT --> GRAPH
  CAP -.-> SRC
  CAP -.-> EVT
  STORE --> FEAT
  GRAPH --> FEAT
  FEAT --> MODELS
  STORE --> EVAL
  EVAL --> AGENTS
  MODELS --> AGENTS
  GRAPH --> AGENTS
  AGENTS --> TOOLS
  TOOLS -. more evidence .-> SRC
  AGENTS --> CASE
  CASE --> REASONER["Reasoner (central, on escalation)"]
  GOV["Resource governor and budgets"] -.-> PERCEPTION
  GOV -.-> REPRESENTATION
  GOV -.-> COGNITION
  GOV -.-> AGENCY
```

The solid arrows carry data. The dotted arrows carry control: the capability registry says what a source can do, the governor limits what every layer may spend, and a tool call asks perception for more evidence.

## Perception

### Sources and the capability registry

A source is a polled collector or an event source. Each one declares, before it runs:

- the metrics, events and entity kinds it can produce;
- the privileges and kernel features it needs;
- a cost class, from C0 to C3, defined in the [budgets](budgets.md#cost-classes-of-a-source);
- the lowest and highest cadence it accepts;
- its failure modes, for example a read that can hang;
- its cardinality bound.

The capability registry holds one state for each declared capability.

| State | Meaning | Example |
|---|---|---|
| Available | Working | |
| Degraded | Working with a known limit | `/proc` mounted with `hidepid=2`, so only some processes are visible |
| Unsupported | The host cannot provide it | A kernel without pressure stall information. A virtual machine with no hardware sensors |
| Denied | The host could provide it and the agent lacks permission | `/proc/<pid>/io` of another user's process. A kernel log restricted by `kernel.dmesg_restrict` |
| Disabled | Switched off by configuration or by the governor | |
| Stuck | Exceeded its deadline and is quarantined | A capacity query on an unresponsive network mount |

Unsupported and Denied are normal, expected states on many hosts. They are reported once, with the reason, and every consumer can read them. A model trained on a signal that the host cannot supply declares that it needs it, and the loader refuses to run it blind.

### Candidate sources

Privileges and interfaces below come from the kernel documentation where a link is given. Entries marked **Verify** are from memory and must be checked on a target kernel before the milestone starts. Cost classes are placeholders until experiment E1 measures them.

| Source | Interface | Privilege | Mode | Milestone |
|---|---|---|---|---|
| Process table | `/proc/<pid>/stat`, `statm`, `status`. Visibility depends on the `hidepid` mount option ([proc](https://docs.kernel.org/filesystems/proc.html)) | None | Polled, C1 per process | M2 |
| Process detail | `/proc/<pid>/io` is governed by ptrace read access ([proc_pid_io(5)](https://man7.org/linux/man-pages/man5/proc_pid_io.5.html)). `fd` counts, `limits`, `smaps_rollup` | Own processes without privilege. Others need ptrace capability | On demand, C1 to C3 | M2, M9 |
| Cgroup tree | cgroup v2 files: `cpu.stat`, `memory.current`, `memory.stat`, `memory.events`, `io.stat`, `pids.*`, `cgroup.events` ([cgroup v2](https://docs.kernel.org/admin-guide/cgroup-v2.html)) | Normally none. **Verify** on hardened hosts | Polled, C2 per cgroup | M2 |
| Pressure | `/proc/pressure/*` with the `total` counters, and per-cgroup `*.pressure` ([PSI](https://docs.kernel.org/accounting/psi.html)) | None | Polled C0, and triggers | M2, M5 |
| Block devices | `/proc/diskstats` including the discard fields ([iostats](https://docs.kernel.org/admin-guide/iostats.html)), `/sys/block/*/queue` | None | Polled, C0 | M3 |
| Filesystems | `statvfs` with a deadline. `/proc/self/mounts` is pollable ([proc_pid_mounts(5)](https://man7.org/linux/man-pages/man5/proc_pid_mounts.5.html)) | None | Polled, plus mount events | M0, M3 |
| Sockets | `NETLINK_SOCK_DIAG` ([sock_diag(7)](https://man7.org/linux/man-pages/man7/sock_diag.7.html)): states, queue sizes, timers, owner inode | **Verify** what an unprivileged caller sees | Polled, C1 to C2 | M4 |
| Network counters | `/proc/net/dev`, `snmp`, `netstat`, `softnet_stat` ([snmp counters](https://docs.kernel.org/networking/snmp_counter.html)), `/sys/class/net` | None | Polled, C0 | M4 |
| Link and address changes | `NETLINK_ROUTE` multicast groups ([netlink](https://man7.org/linux/man-pages/man7/netlink.7.html)) | **Verify** | Event | M5 |
| Kernel log | `/dev/kmsg` ([ABI](https://www.kernel.org/doc/Documentation/ABI/testing/dev-kmsg)). Restricted by `kernel.dmesg_restrict` ([sysctl](https://docs.kernel.org/admin-guide/sysctl/kernel.html)) for `dmesg`. **Verify** for `/dev/kmsg` | May need a capability | Event | M4 |
| Process lifecycle | Process events connector ([connector](https://docs.kernel.org/driver-api/connector.html)) | **Verify**. Historically a network administration capability | Event, with a polled fallback | M5 |
| Device changes | `NETLINK_KOBJECT_UEVENT` | **Verify** | Event | M5 |
| Journal | The systemd journal, as an optional source | Membership of a journal group, usually | Event | M4, optional |
| Systemd units | Derived from cgroup paths first, so no bus is needed. State and restart counts need the system bus | None for the derivation. **Verify** for the bus | Polled | M4, bus optional |
| Hardware health | `/sys/class/hwmon` ([hwmon](https://docs.kernel.org/hwmon/sysfs-interface.html)), `/sys/class/thermal`, EDAC ([edac](https://docs.kernel.org/driver-api/edac.html)), `/sys/class/power_supply` | None | Polled, slow. Mostly Unsupported on virtual machines | M4 |
| Kernel tracing (optional pack) | eBPF programs compiled once against BTF ([BPF](https://docs.kernel.org/bpf/)): run-queue latency, block latency histograms, retransmit tracing | Capabilities for BPF and perf events. **Verify** by kernel version | Event | After M9, behind a feature flag |

Three notes on the table.

- **Hidden processes.** A host mounted with `hidepid=1` or `2` hides other users' processes from an unprivileged agent. That is Degraded, with the reason, and not an empty process table.
- **eBPF.** The agent is a static binary that runs unprivileged. eBPF needs privileges and a kernel with BTF. It therefore ships as an optional pack behind a Cargo feature and a runtime capability check. It is off by default, and it has its own memory budget.
- **The system bus.** A pure-Rust bus client adds dependencies and binary size. The cost is measured before the source is accepted, and the derivation from cgroup paths comes first because it needs nothing.

### Event-driven collection

Polling at a fixed cadence wastes wakeups when nothing happens and reacts late when something does. The kernel offers notifications for the events that matter most.

- Pressure triggers: write `some 150000 1000000` to a pressure file and poll the descriptor. Windows run from 500 ms to 10 s, and an unprivileged caller must use a multiple of 2 s. A notification is rate limited to one per window, and each trigger needs its own descriptor ([PSI](https://docs.kernel.org/accounting/psi.html)).
- Cgroup events: `memory.events`, `pids.events` and `cgroup.events` generate a file modified event when they change, so they can be watched with poll or inotify ([cgroup v2](https://docs.kernel.org/admin-guide/cgroup-v2.html)). `memory.events` is hierarchical, and `memory.events.local` is local to the cgroup.
- Mount changes: `/proc/self/mounts` is pollable.
- Kernel log, process lifecycle, link and device changes through netlink and `/dev/kmsg`. See the table above.

An event does two things. It records the event, with its time, as an observation and a timeline entry. It also asks the scheduler for a short burst of higher-cadence sampling around the affected resource, so the cause is captured while it is still happening. Polling remains the baseline and the reconciliation, because an event source can miss events, and the polled value is what corrects it.

### Adaptive scheduling

A global interval is replaced by a per-source one, with four candidate policies that experiments E3 and E4 compare against fixed cadences at equal CPU.

1. **Fixed per class.** Cheap essential sources at the base cadence, expensive ones slower. This is the baseline.
2. **Surprise driven.** The cadence shortens, down to its floor, when a series departs from its baseline or pressure rises, and relaxes with backoff when it is stable.
3. **Event triggered bursts.** An event raises the cadence of the related sources for a fixed time.
4. **Budget aware.** The governor scales every cadence so that the measured cost meets the budget.

Each source runs under a deadline, on a worker that the scheduling thread never waits on. A source that overruns is marked Stuck and quarantined, and the round carries on without it. The number of workers is bounded by the number of sources, because a thread stuck in the kernel cannot be killed.

## Representation

### Series store

The raw tier stays as it is: a bounded ring per series, at 16 bytes a point. Two changes follow from the gap analysis.

- **Long-horizon tiers for a few series.** Forecasting that a disk fills in a day needs more than the half hour of history the default rule uses. A small set of series, such as free space per mount, available memory and inode use, keeps one-minute and five-minute roll-ups for 24 hours and 14 days, with minimum, maximum, mean and count. About 64 series fit in 6 MiB.
- **Quotas.** Each metric and each source has a cap, so that a growing number of cgroups or interfaces cannot starve series that were registered first.

### Entities and identity

An entity is something the host contains that persists across samples. Identity comes from the kernel, not from a name, and is chosen so that a recycled identifier is never mistaken for the old object.

| Kind | Identity | Why |
|---|---|---|
| Process | Process id with its start time and the boot id | Process ids are recycled |
| Cgroup | The directory's cgroup id, with the path as an attribute | A path can be reused by a new cgroup. **Verify** that the id is stable across recreation |
| Socket | Inode with the network namespace | The pair is unique on a host |
| Listener | Namespace, protocol, address and port | |
| Block device | Major and minor numbers | |
| Mount | Mount id with the device number | |
| Network interface | Interface index with the namespace | |
| Remote endpoint | A salted hash of the address, with port and protocol | Addresses of other hosts are personal data by default. The salt stays on the host |
| File | Device and inode, only for files held by an entity under investigation | Never enumerated in bulk |

Attributes are an open set of key and value pairs, each with provenance. The agent stores the process name and executable path. It does not store command lines or environments by default, because they can contain secrets.

### Temporal knowledge graph

The graph links entities. Every node and edge has a validity interval (first seen, last seen), a source, a confidence and references to the evidence behind it.

| Edge | Source | How it is known |
|---|---|---|
| Parent of | Observed | The process table |
| Member of | Observed | A process belongs to a cgroup, from `/proc/<pid>/cgroup` |
| Listens on | Observed | A socket inode matched to a process's descriptors and to the socket table |
| Connects to | Observed | Both endpoints of a connection on the host resolve to entities. A remote endpoint stays opaque |
| Mounts | Observed | The mount table |
| Uses device | Observed | The per-device lines of a cgroup's `io.stat` |
| Shares resource | Observed | Siblings in a cgroup that has a limit. Processes sharing a device |
| Co-varies with | Inferred | A statistical relation between series of two entities, with a significance and a lag |

Rules that keep the graph honest:

- **Observed and inferred never mix.** An inferred edge carries its confidence and the test that produced it, and it is never promoted to an observed edge. Anything that renders the graph shows the difference.
- **Open world.** A missing edge means unknown. A consumer asks `neighbors(entity, kinds, depth)` and gets back what was seen, plus which sources could not see.
- **Bounded.** At most 20,000 nodes and 100,000 edges by default, with per-kind caps. The least recently seen go first, and entities that an open incident or investigation refers to are protected. Short-lived processes fold into a summary node under their parent, so a fork storm cannot flood the graph.

### Feature extraction

Models need the same numbers in training and on the host. A feature specification is declared in the model's manifest and executed twice, once in Python for training and once in Rust for inference.

| Part | Content |
|---|---|
| Inputs | Series selectors, by metric and label matchers or relative to an entity, such as the entity with the highest memory growth |
| Window | Number of points, at a given resolution |
| Transforms | Identity, logarithm, difference, rate, ratio of two series, robust standardization over a window |
| Gaps | Maximum gap, and a fill rule: none, last value, or interpolation up to a limit |
| Quality | Minimum coverage of the window |

The extractor returns the window with a coverage figure, or `Insufficient` when coverage is below the minimum. A parity test runs both implementations over the same recorded traces and requires equal output within 1e-5. The specification is versioned and hashed into the pack digest, so a model cannot run against features it was not trained on.

## Learning

All training happens offline, in Python, and the agent never trains weights online. What the agent adapts on a host is statistical: baselines, normalization constants and thresholds, estimated robustly from that host's recent data, with no labels needed.

| Model | Purpose | Input | Output | Baseline it must beat |
|---|---|---|---|---|
| Behavioral encoder | Represent normal behavior of an entity class | A window of features per entity | An embedding of 16 to 64 numbers, and a reconstruction or prediction error | Robust z-score and level-shift detection of v0.1 |
| Anomaly scorer | Turn encoder output into a score per entity | Embedding and error | A score, with a per-host threshold from recent data | The same |
| Temporal predictor | Forecast exhaustion and trajectories | A long window | Quantiles of time to a limit | The linear fit of v0.1 |
| Relationship inference | Propose co-variation edges | Windows of two entities | An edge with a confidence | Lagged cross-correlation with multiple-testing control |
| Action selector | Choose the next tool | The belief state | A tool and its arguments | Expected information gain per cost |

The first three are trained with self-supervised objectives, so labeled incidents are not needed to learn what normal looks like: masked reconstruction, next-window prediction, and contrast between windows of the same entity and of different entities. The relationship and action models are research tracks, and the baselines are what ships unless they win.

Runtimes. The native dense-network forward pass of v0.1 remains for the small multilayer perceptrons. Other architectures need an ONNX runtime for Rust, and the choice between candidates is made by measuring binary size, resident memory, operator coverage and latency, and recorded in its own ADR. The [model pack](observers.md#the-model-pack) gains a schema with the feature specification, several named outputs, and calibration metadata.

Outputs and honesty. An output has a type: a score, a quantile, an embedding or a class distribution. It is a probability only if the manifest states a calibration method and the error measured on held-out data. Otherwise it is a score and is labeled as one everywhere. A new model first runs in shadow mode, where it publishes its score and raises no findings, so its behavior can be compared with the evaluators before it can wake anybody.

## Agents

### Anatomy

| Part | Content |
|---|---|
| Goal | What the agent tries to achieve, in terms it can measure |
| Beliefs | A probability distribution over hypotheses, with uncertainty |
| Memory | The shared blackboard, plus private state |
| Observations | Facts it subscribes to: findings, surprises, graph changes, tool results |
| Policy | A function from beliefs and budget to a decision |
| Actions | Typed tools, and requests to the governor |
| Budget | CPU, wall time, tool calls and bytes, with a deadline |
| Lifecycle | Started by a trigger, ends on a conclusion, a budget or a timeout |

The blackboard holds typed facts, each with provenance and a time to live: observations, beliefs, hypotheses, evidence and tool results. It is bounded, and old facts expire. A decision is one of: act with a tool, conclude, wait, or escalate.

### Roles

The roles are generic and say nothing about applications.

- **Sentinel.** One per resource domain. It maintains what is normal for each entity class, using the encoder and robust statistics, and it publishes a surprise with its uncertainty. It can ask for cheap extra sampling of its own watch set and nothing more.
- **Investigator.** Started for an incident or a strong surprise. Its goal is to reduce uncertainty about the cause. It forms hypotheses, picks tools by value and cost, updates its beliefs, and ends with a conclusion.
- **Cartographer.** Keeps the graph accurate for the entities that matter. It reconciles events with polled state and proposes a probe for an entity that is important and poorly known.

### Hypotheses

A hypothesis is a mechanism, expressed in terms of kernel resources and lifecycle events. It never names an application. The set is a prior about how Linux hosts fail, and it is evaluated and extended in experiment E9, only with entries at this level.

| Mechanism | Generic signature | Discriminating tools |
|---|---|---|
| Resource saturation | Pressure rising for a resource, utilization near capacity, a growing run queue | Top consumers of the resource, detail of their cgroups |
| Resource growth | A steady rise in one entity's memory, descriptors, threads or disk use | History of the entity, descriptor summary, memory detail |
| Contention | One entity's use rises while another's throttling, pressure or latency rises, with a shared resource | Detail of both, per-device I/O, shared limits |
| Limit reached | Use at a cgroup limit or a resource limit, with the matching counter moving | Cgroup detail, limits |
| Dependency degradation | Errors, resets, retransmits or latency rising on edges to a peer, or the peer's state changing | Socket slice of the entity, detail of the peer |
| Hardware or kernel fault | Kernel log events, device errors, link flaps, sensor readings | Kernel log window, device detail |
| Environmental change | Lifecycle events such as new or restarted entities before a shift in behavior | Graph timeline |
| Undetermined | Always present, never zero | |

The table is Illustrative. It shows the level of abstraction, and the real set is a result.

### Active perception

The investigator chooses its next tool by what the tool is expected to teach, divided by what it costs.

```mermaid
flowchart LR
  F["Finding or surprise"] --> H["Form hypotheses<br/>from graph and evidence"]
  H --> B["Belief state<br/>and its entropy"]
  B --> S["Score each tool:<br/>information gain per cost,<br/>gated by risk"]
  S --> T["Run the best tool<br/>within budget"]
  T --> U["Update beliefs,<br/>record evidence"]
  U --> D{"Entropy low enough?"}
  D -- yes --> R["Conclude, with<br/>uncertainty and evidence"]
  D -- no, budget left --> S
  D -- no, budget spent --> E["Escalate with a case file"]
```

For beliefs `b` over hypotheses and a tool `a` with possible outcomes `o`:

```
gain(a)  = H(b) - sum over o of P(o | a) * H(b | o, a)
score(a) = gain(a) / (cost(a) + lambda * risk(a))
```

The agent runs the highest-scoring tool above a minimum gain, and stops when the entropy is low enough, when the budget is spent, or when no tool is worth its cost. `H` is entropy. Outcomes are discretized into a few levels, so with at most eight hypotheses, twelve tools and four outcome levels the computation is negligible next to the cost of the tools.

What the formula needs is `P(o | h, a)`, how likely each outcome of a tool is under each hypothesis. These are modeling assumptions and not facts. The first version derives them from kernel semantics and calibrates them against fault-injection runs in the Lab. They are versioned, they are evaluated in experiment E9, and a belief is reported as uncalibrated until its reliability has been measured. This is the hardest part of the design. If the tables cannot be made accurate without per-application knowledge, then this part fails its acceptance criteria and is dropped from the default configuration.

### Tools

A tool has typed inputs and outputs, declared capabilities, a cost model, a risk class and a timeout. Arguments are entity identifiers that are validated against the graph, never paths, process ids or command lines supplied by a caller. A tool runs inside the agent and does not start a process.

| Risk class | Meaning | Default |
|---|---|---|
| Passive | Negligible effect on the host. Reading a small file | Allowed |
| Perturbing | Can cost the host something: it takes a kernel lock, reads many files or runs long | Allowed within the budget, and shed first by the governor |
| Privileged | Needs a capability the agent may not have | Allowed only if granted, and unavailable otherwise |
| Intrusive | Attaches to the kernel or alters state | Off by default. Needs its own ADR |

Illustrative first set. All are read-only.

| Tool | Reads | Class |
|---|---|---|
| Top consumers | The process table and cgroup tree already in memory | Passive |
| Process detail | `status`, `stat`, `limits`, `cgroup` of one process | Passive |
| Descriptor summary | A count of descriptors by kind, for one process, with a cap | Perturbing |
| Memory breakdown | `smaps_rollup` of one process | Perturbing |
| Cgroup detail | `cpu.stat`, `memory.stat`, `memory.events`, `io.stat`, `pids.*` | Passive |
| Socket slice | The socket table filtered by entity | Perturbing |
| Kernel log window | A time range of the kernel log | Passive, or Denied |
| Device detail | Statistics and queue settings of one block device | Passive |
| Burst sampling | A short, higher-rate sample of a chosen set of series | Perturbing |

The memory breakdown is Perturbing for a measured reason: on the development machine it cost about 2.2 ms a process, two hundred times a read of `stat`, and it is the kind of read the budgets keep to a few processes.

### Outcomes

An investigation ends in one of three results: a conclusion with its evidence and remaining uncertainty, an escalation with a case file, or "undetermined". Undetermined is a valid and counted result, and it is better than a confident guess. A conclusion never states more than its evidence supports.

## Escalation to the Reasoner

The Reasoner is invoked when an investigation ends without a confident conclusion, when beliefs conflict, or when a person asks. It receives a case file, which is a typed structure. The case file is the context packet of the [architecture](architecture.md#example-context-packet), extended with beliefs, evidence provenance and the list of what the host could not provide.

- the incident and its correlated timeline;
- the top hypotheses with their beliefs and the evidence for and against each;
- the entities involved and their graph neighborhood, bounded in size;
- what is unknown and what the host could not provide, from the capability registry;
- the tools that were run, their results in summary and their cost;
- the budget spent.

The Reasoner may propose additional tool calls. The local policy decides whether to run them. Its answer must cite evidence identifiers, and a verifier rejects an answer that cites a fact that is not in the case file. The Reasoner never runs anything. The case file replaces a dump of raw metrics, which is what experiment E10 tests.

## Safety

- **Read only.** The agent reads kernel interfaces and writes only its own files. A test traces system calls and fails on any process execution or any write outside the agent's directories.
- **Enforcement.** Landlock and seccomp are candidates for enforcing the read-only property in the kernel and not only in the code. A separate ADR decides, before any tool above the Passive class exists. Landlock needs a kernel that supports it, so it is applied when available and its absence is reported as a capability state ([Landlock](https://docs.kernel.org/userspace-api/landlock.html)).
- **No free-form execution.** There is no shell, no command line and no path from a caller in any tool.
- **Privacy.** No command lines, environments or remote addresses in clear text by default. The salt of the address hash never leaves the host.
- **Remediation is separate.** It stays behind its own policy engine and ADR. The autonomy levels in [Security](security.md) still apply, and this plan stops at observation and investigation.

## Data contracts

Records get a schema version and enough context for a consumer to detect gaps. The sketch is Illustrative.

```json
{
  "schema": 2,
  "record": "finding",
  "agent": { "id": "a1", "boot_id": "b7", "version": "0.2.0" },
  "seq": 1204,
  "at": 1797011046688,
  "observer": { "kind": "model", "id": "memory-nano", "version": "0.1.0", "digest": "sha256:0f3a" },
  "rule": "memory.exhaustion_forecast",
  "domain": "memory",
  "severity": "warning",
  "phase": "opened",
  "subject": { "metric": "mem.available_bytes", "entity": "host" },
  "summary": "Available memory will run out",
  "evidence": [
    { "id": "e1", "kind": "series_window", "series": "mem.available_bytes",
      "from": 1797009246688, "to": 1797011046688, "points": 180,
      "min": 412000000, "max": 903000000, "last": 421000000,
      "source": "procfs:/proc/meminfo", "quality": "observed" }
  ],
  "prediction": {
    "kind": "time_to_limit", "status": "estimated",
    "point_seconds": 5400, "low_seconds": 3600, "high_seconds": 9000,
    "level": 0.8, "method": "least_squares", "calibrated": false
  },
  "data_quality": [
    { "input": "pressure.some_avg10{resource=memory}", "state": "unsupported",
      "reason": "pressure stall information is off" }
  ],
  "investigation": null
}
```

An incident record gains a correlated timeline of findings, entity events, tool results and belief updates, the entities involved, references to investigations, and the quality of the inputs. An incident stops being one per domain. It groups by entity and time, and the domain remains a label. An investigation record holds the trigger, the hypotheses with their beliefs over time, each step with the tool, its arguments, its cost and its evidence, the conclusion, and the budget spent.

The agent also reports on itself, as series: CPU and memory by component, collection latency by source, queue depth, dropped records by reason, inference latency by model, and the governor level.

## What stays from v0.1

The design reuses the working parts and does not rewrite them.

- The `Collector` trait and the thirteen collectors. They gain a declaration of capabilities and cost.
- `SeriesStore` and its ring buffers, with quotas and the added tiers.
- The `Observer` trait, the pipeline with its fault isolation, hysteresis, and the threshold, forecast, anomaly and shift evaluators.
- The incident tracker, extended and not replaced.
- The model pack format, the loader and its integrity checks, and the memory budget of [ADR 0004](adr/0004-host-model-memory-budget.md).
- The TOML configuration, the status file, the health probe, the packaging and the CI.

## Open questions

- **Outcome models without application knowledge.** Can `P(o | h, a)` reach useful accuracy from kernel semantics and Lab calibration alone? Experiment E9 answers it.
- **Graph learning at this size.** Can a learned model of relationships fit the CPU and memory budgets and beat lagged correlation? It is a research track, and the baseline ships first.
- **Zero-shot behavior.** Does an encoder trained on some workloads separate normal from abnormal on workloads it never saw? Experiment E6 answers it, and a negative result is a result.
- **The system bus and eBPF.** Their cost in size, memory and privileges against their value. Both are measured before they are accepted.
- **Privacy of the graph.** What is stored about remote endpoints, and what leaves the host once a Hub exists.
- **Fleet scope.** This design is per host. A graph across hosts belongs to the Hub and is out of scope here.
