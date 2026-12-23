# Gap analysis

This page compares the v0.1 agent, as it exists, with the two directions that the project has taken: a native Linux perception layer that understands unknown environments, and an agent runtime with a Coder, providers and tools. It ends in a prioritized list that the [roadmap](roadmap.md) turns into milestones with experiments, acceptance criteria and budgets.

- **Basis:** the repository at commit `83915d6`, read on 2026-12-11, with its 619 tests, its 13 collectors, its 130 commits and the existing documents.
- **Measurements:** taken on one development host, Linux 7.0.0-44 with 8 logical CPUs. They show orders of magnitude and not guarantees. The [budgets](budgets.md) page says how they will be measured properly.
- **Nothing here is implemented.** This is the analysis that comes before the work, and the plan waits for approval. That was true on 2026-12-11. The [update of 2026-12-22](#update-of-2026-12-22) says which gaps the first wave of work has since built, and the [update of 2026-12-23](#update-of-2026-12-23) says which the second wave built.

## Update of 2026-12-22

The analysis below is kept as it was written. A first wave of work followed it, with the status of each milestone in the [roadmap](roadmap.md), and this table says which gaps it built, with the limits that the roadmap states. A gap that is built is not measured: the experiments and the reference hosts are still open.

| Gaps | State | Where |
|---|---|---|
| SC-2 to SC-7 | Built. Schedules by cost class, the governor, bounded sink queues, the caps reported, reload on SIGHUP, and the series about the agent itself | M1, [budgets](budgets.md) |
| DM-6, DM-7, IN-6 | Built. Per-owner quotas, 1 minute and 10 minute tiers, persisted baselines | M1 |
| PC-1, PC-2, PC-11 | Built, off by default. The process scan, cgroup discovery and per-core CPU | M2, M3 |
| PC-4, PC-5, PC-6, PC-7, PC-8, PC-12 | Built as optional collectors, off by default. Journald, D-Bus and netlink `sock_diag` are not built | M3, M4 |
| PC-9 | The event sources exist as a library and the agent does not start them yet | M5 |
| PC-10, CG-1 to CG-4 | Built, off by default: the probes, the case file and the bounded investigation. The criterion of E9 on cost is not met | M9, [investigation](investigation.md) |
| PC-13 | Not built. There is no way to compile and load an eBPF program in the build environment | [ADR 0027](adr/0027-ebpf-not-built-until-it-can-be-compiled-and-run.md) |
| EN-1, EN-2, EN-4 | Built, off by default. EN-3, the inference of dependencies, is not built | M2, M6 |
| IN-1, IN-2, IN-4, IN-5 | Built: the feature specification, the GRU, the TCN, the autoencoder, calibration and shadow mode. No model of these architectures is trained | M7 |
| IN-7 | Not built | M8b |
| CG-5, HB-1 | Partly built behind features: the Hub, its transport and its store. HB-2, the Console, and HB-3, the OpenTelemetry sink, are not built | M10 |
| AR-1 to AR-6, TL-1 to TL-4 | Built as libraries and behind features: providers, credentials, the harness, approvals, the audit chain, the tool engine, the policy, the sandbox tiers and the MCP client and server. No adapter ran against a real service | I0 to I2, I4, I5, I7 |
| TL-3 | Built: an executor with four actions, behind the `harness` feature | I9 |
| CD-1, CD-4 | Built in part: repository access, search, symbols and patches, and the data side of the trajectories. Linking runtime evidence to code, test execution and the Coder are not built | I4, I6, I8 |
| TE-4 | Built: the Lab runner and one short campaign. Nothing shows yet that the rules beat a plain threshold on held-out workloads | M8, [the Bench](bench.md) |

## Update of 2026-12-23

A second wave followed, with the same limits: what is built is not measured on a reference host, and everything that talks to a model was tested against scripted servers and not run against a real model.

| Gaps | State | Where |
|---|---|---|
| PC-7, PC-8, and the `sock_diag` part of PC-4 to PC-6 | Built as optional collectors, off by default: `journal` (one fixed `journalctl` call), `systemd-units` over a minimal read-only D-Bus client, `sock-diag` over `NETLINK_SOCK_DIAG`, a persisted kernel log position, per-core I/O wait and cgroup pressure states. The features `dbus` and `journal` are off in the releases, and the new collectors are unverified under the shipped unit, which allows only `AF_UNIX`, and in a container | M3, M4, [ADR 0066](adr/0066-journald-and-d-bus-are-approved-sources-with-bounded-exceptions.md) to [ADR 0069](adr/0069-lifecycle-event-sources-keep-counts-and-the-kernel-log-position-is-opt-in.md) |
| PC-9 | Library sources for netlink link and route groups, cgroup create and delete over inotify, and process lifecycle over the process connector. The agent starts none of them, and the cgroup source was not observed against real inotify events | M5 |
| PC-13 | Still not built. The host has `unprivileged_bpf_disabled=2`, no clang or bpf-linker and no root | [ADR 0027](adr/0027-ebpf-not-built-until-it-can-be-compiled-and-run.md) |
| Exhaustion forecasting | Built: `sysora predict` and the forecast rules share one core, with a range, a confidence label and named refusals. The range is uncalibrated and no probability is shown | M3, [ADR 0052](adr/0052-one-forecasting-core-serves-the-detectors-and-predict.md) |
| The Reasoner (I3) | Built, not released: `sysora reason` and `sysora reason eval`, a harness role whose answers are checked in code. Not run against a real model | I3, [investigation](investigation.md#the-reasoner) |
| CD-2, CD-3 | Built, not released: locating files from generic runtime facts, isolated workspaces, test discovery and execution, a comparison of the base with the patched tree and a deterministic review of the patch. Pull requests, the microVM tier and a run against a real model are not built | I6, [the Coder](agent-runtime.md#sysora-coder) |
| CG-5, HB-1, HB-2, HB-3 | Built behind features: status snapshots and case files sent to the Hub, an operator listener over mutual TLS, a read-only Console (`sysora hub console`) and the Rust and Node SDKs, optional notifications and an optional OpenTelemetry export in the Hub. Not built: executor authority of the Hub, an authenticated Console, several tenants per Console, live updates and the scaling of the Hub | M10, [the Console](console.md) |

## Summary

**What v0.1 gets right.** It is small and honest about being small: about 4.9 MiB resident, 0.02% of a core at a 10 second interval, 0.25% at one second, and a 3.0 MB binary. Its layering is clean, with sensing, storage, evaluation, models and the agent in separate crates that depend downward. It has strict configuration, panic isolation around every observer, hysteresis, incidents grouped by domain, a model pack format with integrity and memory checks, offline cloud detection, and `HostPaths` for observing a node from a pod. Most of its metric formulas are correct against the kernel documentation and against paired measurements ([Metric correctness](#metric-correctness)).

**Where it falls short of the goal.**

1. **It cannot say "I do not know".** A sample is a bare number. Missing, unsupported, denied, stale and insufficient are not states, so a consumer cannot tell an idle host from a blind agent, and the rule against fabricated data cannot be enforced by types.
2. **One slow read stops everything.** The loop is single threaded with no read deadline and synchronous sinks. A hung network filesystem blocks collection, evaluation, status writes and shutdown.
3. **It sees little of the host.** Only its own process, at most 16 listed cgroups, and no per-process, per-socket or per-unit attribution. Everything is polled, and nothing reacts to events.
4. **It has no way to decide what to look at.** Evaluators judge what collectors already gathered. There is no entity graph, no hypotheses, no typed investigative tools and no escalation path.
5. **Nothing has been trained, and nothing can be evaluated yet.** There is no recorder, no replay, no Lab, no fault injection and no comparison showing that the detectors beat a threshold. This is a research gap before it is an engineering one.
6. **The whole intelligence and execution plane is absent.** No providers, harness, tools, permissions, sandbox, audit, Coder or MCP. This is expected for v0.1, and it is the largest piece of new work.
7. **A few collectors have verified defects.** Two of them matter in practice: a containerized agent can report the whole host's CPU as its own, and a retransmit ratio can reach the critical threshold at trivial traffic.

```mermaid
flowchart LR
  subgraph PER["Perception"]
    P1["13 collectors<br/>exists"]
    P2["Processes, cgroup tree,<br/>sockets, kernel log<br/>missing"]
    P3["Events and adaptive<br/>scheduling<br/>missing"]
  end
  subgraph REP["Representation"]
    R1["Series store<br/>exists, no quality states"]
    R2["Entities and graph<br/>missing"]
    R3["Feature spec and<br/>trained models<br/>missing"]
  end
  subgraph COG["Cognition"]
    C1["Evaluators and incidents<br/>exists"]
    C2["Host agents, probes,<br/>case files<br/>missing"]
  end
  subgraph INT["Intelligence plane"]
    I1["Providers, harness,<br/>tools, Coder, MCP<br/>missing"]
  end
  subgraph EXE["Execution plane"]
    E1["Policy, executor,<br/>sandbox, audit<br/>missing"]
  end
  PER --> REP --> COG --> INT --> EXE
  classDef have fill:#e6f4ea,stroke:#2f7d32
  classDef gap fill:#fdecea,stroke:#c62828
  class P1,R1,C1 have
  class P2,P3,R2,R3,C2,I1,E1 gap
```

## Method

Each finding names the kind of evidence behind it.

| Tag | Meaning |
|---|---|
| code | Read in the repository at the commit above |
| run | Measured on the development host |
| doc | Stated by the kernel documentation or a manual page, named where it is used |
| audit | Found by an independent line-by-line audit of the collectors against kernel sources and a paired measurement, and then re-checked by reading the code and, where cheap, by running it |
| design | Follows from the requirements and the [threat model](threat-model.md), with no measurement behind it |

Priorities:

| Priority | Meaning |
|---|---|
| P0 | Correctness, safety or honesty of what already exists, or a prerequisite that every later item builds on. Done first |
| P1 | Needed for the central goal: diagnostic intelligence per unit of overhead |
| P2 | Needed for completeness, scale or operations |
| P3 | Optional, or research that may not pay off |

The audit work has a limit that applies to every `audit` tag: it covered one kernel on one host. Hot-plug, cgroup namespaces and some error paths were checked from source or simulated, and the proposed tests were reasoned and not compiled.

## What exists

This table is the baseline of the audit, the state of commit `83915d6`. It is not updated as the work goes on: the [roadmap](roadmap.md) and the [changelog](../CHANGELOG.md) record what changed since. A line that is now clearly out of date keeps its baseline figure and adds the present state after `Now:`.

| Area | State |
|---|---|
| Collectors | 13: CPU, memory, load, uptime, disk, filesystem, network, TCP, vmstat, pressure, cgroup, process, limits. About 76 metric names and 123 to 130 series per snapshot. Now: 82 metrics in the catalog, four of them the `agent.*` metrics of the process collector |
| Store | Ring buffer of 360 points per series, at most 4,096 series, first come first served, stale series evicted |
| Evaluators | 47 default rules across threshold, forecast, anomaly and shift evaluators, with hysteresis, and incidents grouped by domain |
| Models | A pack format with integrity checks and a memory budget, a dense network forward pass (`mlp` only), and a model observer. No trained model exists. Now: `sysora-ml train` makes a pack from recorded runs, and its first pack, `sysora-trained`, ships three Nano models with Lab evidence only |
| Records | Findings and incident events as JSON lines on stdout and in a rotating file |
| Operations | Status file, `sysora health` probe, `doctor`, strict TOML configuration, Dockerfile, hardened systemd unit and a DaemonSet. Now: also `sysora init`, an interactive setup that writes the configuration file for the settings that exist, a configuration file in the user directory, `sysora agent start` and `sysora stop` to run and stop a background agent through the status file, `sysora incidents` to read the incidents that an agent wrote, `sysora diagnose` for a short check of the host, and `sysora models install` to put a verified model pack in place |
| Tests | 619, with fake hosts and fixtures. No fuzzing, no property tests, no benchmarks in CI. Now: 1323 by the same count, which is 1308 `#[test]` attributes and 15 README examples against 605 and 14 at the baseline. The last full run passed 1320 of them and ignored 3. Among them is a damaged-file test of the collectors, `crates/collectors/tests/robustness.rs`, which runs every collector on randomly damaged files of a fake host. CI runs it with 400 seeds, and `.github/workflows/nightly.yml` runs it every day with 150,000 seeds. Of its eight scheduled runs on GitHub, from 2026-12-16 to 2026-12-22, seven passed in 34 to 50 minutes and one reached the 60 minute limit of the job and was cancelled, so the limit is now 90 minutes. This is seeded random damage and not coverage-guided fuzzing |

## Findings

### Data model and honesty

| ID | Gap | Evidence | Priority | Plan |
|---|---|---|---|---|
| DM-1 | A `Sample` is a metric, labels, an `f64` and a time. There is no representation of missing, unsupported, denied, stale or insufficient, so absence and zero look alike to every consumer | code (`telemetry/sample.rs`) | P0 | [ADR 0011](adr/0011-explicit-data-quality-and-capability-registry.md), M0 |
| DM-2 | Evaluators emit nothing when history is too short, and nothing says so. A forecast rule waits for 60 points, and the operator sees silence | code (`observers/forecast.rs`) | P0 | M0 |
| DM-3 | Health exists per collector and not per source. A denied read and an unsupported kernel look the same, and a sub-source that disappears leaves the collector marked healthy | code, audit (`collectors/error.rs`, `set.rs`) | P0 | M0, capability registry |
| DM-4 | Records have no schema version, no boot identifier and no sequence number, so a consumer cannot detect a restart, a gap or a replay | code (`agent/sink.rs`, `observers/finding.rs`) | P0 | M0 |
| DM-5 | A finding carries numeric evidence in a map and nothing else. There is no reference to the series window it came from, no model version, no prediction with its uncertainty, no link to an investigation and no timeline across a incident | code | P1 | M0 for the schema, M9 for the content |
| DM-6 | The series cap is global and first come. A source that creates many series, such as cgroups or mounts, can starve others, and the agent cannot say which owner was refused | code (`event-engine/store.rs`) | P1 | Quotas per owner, M0 and M1 |
| DM-7 | History is one hour at a 10 second interval and six minutes at one second. There is no coarser tier, so nothing can see a daily pattern, and baselines are lost at every restart | code | P1 | Multi-resolution tiers and persisted baselines, M1 |

### Scheduling and resource control

| ID | Gap | Evidence | Priority | Plan |
|---|---|---|---|---|
| SC-1 | No per-collector deadline. The tick runs every collector in sequence on one thread, so a `statvfs` on a hung network mount, or a stuck sysfs read, blocks collection, evaluation, the status write and shutdown, which is only checked between rounds. The default filesystem list includes `nfs` and `cifs`. Comparable agents have had exactly this outage | code, [related work](related-work.md#what-they-teach) | P0 | Read watchdog and skip with backoff, M0 |
| SC-2 | One global interval. Every source runs at the same cadence whatever it costs and however fast its signal changes | code (`agent/schedule.rs`) | P1 | Per-source adaptive schedules, M1, experiment E3 |
| SC-3 | Sinks are synchronous and have no queue or drop policy. A blocked stdout pipe stalls the tick | code (`agent/sink.rs`, `tick.rs`) | P0 | Bounded queue per sink with a counted drop policy, M1 |
| SC-4 | The agent measures its own resident memory and CPU as series but does not act on them. There is no governor and no graceful degradation | code (`agent.rs`, `vitals`) | P1 | [Governor](budgets.md#the-governor), M1 |
| SC-5 | Caps are silent. Disks, interfaces, cgroups and mounts are truncated at 32, 32, 16 and 64, with no counter and no status line | audit | P1 | Report every cap that was hit, M1 |
| SC-6 | No configuration reload. The agent reads its configuration at start | code, roadmap | P2 | Reload that keeps the last good configuration, M1 |
| SC-7 | Internal observability is partial. The agent reports its resources and collector health, and not queue depth, dropped events, per-stage latency or inference latency, because those things do not exist yet | code | P1 | M1, extended by each milestone |

### Perception coverage

Costs below are from the [budgets](budgets.md#cost-classes-of-a-source) page, measured on the development host.

| ID | Gap | Evidence | Priority | Plan |
|---|---|---|---|---|
| PC-1 | Processes: only the agent itself. No top consumers, no attribution of CPU, memory, I/O or descriptors to processes, no growth rates. A `stat` read costs about 10 microseconds per process, and a `smaps_rollup` read about 2.2 milliseconds, so the scan must be tiered by cost | code, run | P1 | M2, experiments E1 and E2 |
| PC-2 | Cgroups: the agent's own cgroup plus at most 16 listed paths. No discovery, no `io.stat`, `memory.high`, `pids.events` or `cgroup.events`, no per-cgroup PSI totals | code | P1 | Bounded discovery walk, M2 |
| PC-3 | Pressure: averages only. No `total` counters, which allow exact rates over any interval, and no poll triggers for sub-interval bursts | code, doc ([PSI](https://docs.kernel.org/accounting/psi.html)) | P1 | M2 for totals, M5 for triggers |
| PC-4 | Memory: no commit accounting, slab and unreclaimable slab, dirty and writeback, page tables, hugepages, or reclaim and thrashing counters. The OOM victim is never named | code, [related work](related-work.md#what-sysora-lacks-against-them) | P1 | M3 and M4 |
| PC-5 | Network: only the `Tcp:` rows of `snmp`. No `TcpExt` (listen overflows and drops, timeouts, SYN retransmits, receive queue drops), UDP buffer errors, softnet drops, socket states or conntrack statistics | code | P1 | M4 |
| PC-6 | Storage: capacity, inodes, throughput, IOPS and latency exist. Missing: read-only detection beyond the `ro` option (including `emergency_ro`), discard and flush fields, RAID state, SMART and NVMe health | code, audit | P2 | M3, M4 |
| PC-7 | No kernel log and no journal. OOM victims, block I/O errors and filesystem errors are visible only there. Journald collection is a v0.1 open item | code, roadmap | P1 | M4 for the source, M5 for events |
| PC-8 | No unit state. Systemd units can be derived from cgroup paths with no bus, and failed units need the bus | design | P2 | M4 |
| PC-9 | No event-driven source at all. Pressure triggers, `memory.events` and mount changes can be polled by the kernel's own mechanisms, and process, route and device events come from netlink | design | P1 | M5, experiment E4 |
| PC-10 | No on-demand probes. Expensive investigations have no entry point | design | P1 | M9 |
| PC-11 | CPU is aggregate only. No per-core view, and system, IRQ and soft IRQ are merged in one series | code | P3 | M3 |
| PC-12 | No hardware health: temperatures, thermal throttling, ECC | design | P3 | M4 |
| PC-13 | No eBPF. Its additions over procfs are low-rate: retransmit tracing with the peer, OOM victim at the event, exec and exit churn, block latency histograms. Comparable projects have moved away from it for privilege and stability reasons | [related work](related-work.md#ebpf-and-kubernetes-native-tools) | P3 | Optional pack after M9, gated by experiment E2 |

### Entities and relationships

| ID | Gap | Evidence | Priority | Plan |
|---|---|---|---|---|
| EN-1 | There is no entity identity. A series is a metric with string labels. Nothing survives a process identifier being reused, a container being rebuilt or a unit being restarted | code | P1 | Entity table with stable identity, M2 |
| EN-2 | No relationships between processes, cgroups, units, containers, sockets, mounts and devices | code | P1 | Temporal graph, M6, experiment E8 |
| EN-3 | No dependency discovery. Which process talks to which peer is available from socket diagnostics and mapping inodes to owners, without privileges for the agent's own processes | design | P2 | M4 and M6 |
| EN-4 | No lifecycle: first seen, last seen, restarts | design | P1 | M6 |

### Intelligence interfaces

| ID | Gap | Evidence | Priority | Plan |
|---|---|---|---|---|
| IN-1 | There is no feature specification. A model reads a plain window of one series with a mean and a deviation. No rates of change, multi-scale summaries, calendar features or masks for missing data | code (`models/input.rs`) | P1 | Shared specification with Python and Rust parity tests, M7 |
| IN-2 | One architecture, `mlp`, and one sigmoid output. No sequence models, no several named outputs, no calibration metadata, no ONNX | code | P1 | Decide the runtime by measurement, M7 |
| IN-3 | No trained model, no recorder, no dataset, no training code. `ml/` is a skeleton. Now: a recorder, replay, a training pipeline and a first pack trained on 80 Lab runs exist, and no dataset is published | code | P0 for research | Recorder and replay, M8, experiment E0 |
| IN-4 | A model gives a score and no uncertainty. There is no calibration and no way to say "I am not sure" | design | P2 | M7 |
| IN-5 | No shadow mode for a new model, which would publish its score without raising findings | design | P1 | M7 |
| IN-6 | Adaptive baselines are in memory only. A restart forgets them, and there is no seasonality | code | P2 | Persisted compact baselines, M1 and M7 |
| IN-7 | No self-supervised behavioral encoder and no evidence about generalization to unseen workloads or about personalization | design | P1, research | M7 and M8, experiments E6 and E7 |

### Cognition

| ID | Gap | Evidence | Priority | Plan |
|---|---|---|---|---|
| CG-1 | There is no agent. This is the intended state of v0.1, where observers evaluate and nothing chooses evidence | code | P1 | M9, [ADR 0012](adr/0012-agents-separate-from-sensing.md) |
| CG-2 | No shared memory, hypotheses or case file. The context packet exists only on paper | docs | P1 | M9 |
| CG-3 | No typed tools with a declared cost, risk and capabilities | code | P1 | M9 |
| CG-4 | No active perception: selection of the next observation by expected information gain per cost | design | P1 | M9, experiment E9 |
| CG-5 | No escalation. There is nowhere to escalate to | code | P1 | M10, experiment E10 |

### Providers, harness and tools

| ID | Gap | Evidence | Priority | Plan |
|---|---|---|---|---|
| AR-1 | No provider abstraction, no HTTP or TLS client and no async runtime. This is by design on the host and has to be built on the intelligence plane | code | P1 | I0, [ADR 0013](adr/0013-host-and-intelligence-planes.md) and [ADR 0015](adr/0015-model-providers-data-classes-and-egress.md) |
| AR-2 | No sessions, task state, loop, context construction or compression, budgets or cancellation | code | P1 | I1 |
| AR-3 | No credential handling and no provider configuration. The TOML file is edited by hand, `sysora config` only checks and shows it, and there is no `init` flow. Now: `sysora init` exists for the settings that the agent reads. It offers no provider or credential setting, because nothing reads one, so the gap stays open | code | P1 | I0 |
| AR-4 | No approvals, no escalation flow and no tamper-evident audit record | code | P0 before any tool exists | I1, I2 |
| AR-5 | No MCP client or server | code | P2 | I4, I7 |
| AR-6 | No independent verification of results | design | P1 | I1, I6 |

### Execution and safety

| ID | Gap | Evidence | Priority | Plan |
|---|---|---|---|---|
| TL-1 | No tool trait, registry, schemas, grants or policy engine. Permissions cannot be enforced because nothing exists to enforce them on | code | P0 before any tool | I2, [ADR 0014](adr/0014-reasoning-separate-from-execution.md) |
| TL-2 | No sandbox, no isolated workspace and no resource-limited execution | code | P0 before running any repository code | I5 |
| TL-3 | No executor and no action catalog. The first catalog is empty on purpose | design | P1 | I9 |
| TL-4 | No security test suite: no injection corpus, sandbox escape tests, policy bypass tests or audit tamper tests | design | P0 with TL-1 | Alongside I2, I5 and I9, experiment E11 |
| TL-5 | What is already good and must be kept: `unsafe` is forbidden in the workspace, the agent runs unprivileged and the systemd unit is hardened | code | Keep | [Modules](modules.md#principles) |

### Code intelligence and the Coder

| ID | Gap | Evidence | Priority | Plan |
|---|---|---|---|---|
| CD-1 | No repository access, search, syntax queries, symbol discovery or patch tools. Git must run with hooks and configured commands disabled | design | P1 | I4 |
| CD-2 | No link from runtime evidence to code: executable and build identifiers, working directory and image labels, stack trace parsing, deployment history | design | P1 | I6, experiment E13 |
| CD-3 | No test discovery or execution in isolation, no base against patched comparison, no regression detection, no diff review, no pull request tooling | design | P1 | I5 and I6, experiment E14 |
| CD-4 | No trajectory format, no dataset pipeline, no training code for the Reasoner and the Coder, and no evaluation by execution | design | P1, research | I8, experiment E15 |

### Hub, transport and storage

| ID | Gap | Evidence | Priority | Plan |
|---|---|---|---|---|
| HB-1 | No Hub, no transport, no mutual TLS, no spool or store-and-forward, no per-host identity. Records leave only to stdout and a local file | code | P1 | M10, wire protocol ADR |
| HB-2 | No Console or API | code | P2 | After M10 |
| HB-3 | OpenTelemetry export does not exist, and it must stay optional when it does | [ADR 0003](adr/0003-self-contained-observability-stack.md) | P3 | An optional sink, after M10 |

### Testing and evaluation

| ID | Gap | Evidence | Priority | Plan |
|---|---|---|---|---|
| TE-1 | No fuzzing or property tests for parsers that read bytes controlled by other processes: odd process names, mount paths with newlines, huge values. The audit found that one malformed file aborts its siblings and that reads have no size cap | audit | P0 | Fuzz targets per parser, M0 |
| TE-2 | Fixtures are synthetic. There are no golden files captured on real kernels, and no check against reference tools such as `iostat`, `free`, `vmstat` and `df` | audit | P1 | Golden fixtures and a cross-check script, M0 |
| TE-3 | No benchmarks and no overhead regression test in CI. The 4 GB host benchmark with and without the agent has not been run | code, roadmap | P0 | M1, experiment E1 |
| TE-4 | No Lab, no fault injection, no ground truth, no baseline comparison. Nothing shows that the 47 rules beat a plain threshold. Now: two Lab scripts inject four faults and write the fault timelines, `sysora-ml evaluate` scores alerts against them with the baseline B1, the agent was scored against B1 in two campaigns, and the rules were set against the first model pack in virtual machines. There is still no isolated Lab, no B2 and no campaign over the fault catalog | code | P0 for research | M8, experiments E0 and E2 |
| TE-5 | The DaemonSet has not run on a real cluster, and the image has run only in Docker on one host | roadmap | P2 | v0.1 close-out |
| TE-6 | The release workflow ran for `v0.1.0-alpha.1` and `v0.1.0-alpha.2`. Signing and provenance have never run, the three npm packages were published by hand, and the `npm` job of the workflow has not run | roadmap | P2 | M10 |

### Metric correctness

Two independent audits read every collector against the kernel documentation, the kernel source and the manual pages, and ran a paired five and ten second measurement against `iostat`, `free`, `vmstat`, `mpstat`, `df` and polling of the kernel files. This section reports what they found after each defect was checked against the code here.

**Result.** Of 39 metric names in memory, vmstat, pressure, load, uptime, CPU, process and limits, 12 are correct, 14 are correct with a caveat, one is questionable and one is incorrect, with no high-severity defect. In filesystem, disk, network, TCP and cgroup, every formula matches its reference and the measured values, except one wrong attribution and one questionable metric. The measured agreement was close: disk bytes and operations within 0.1% of `iostat`, CPU shares within 0.05% of `mpstat`, filesystem sizes equal to `df`, major faults within 2.6% on 36 events, and TCP counters equal to `snmp`.

Formulas that were checked and are right include: memory used as total minus available, as `free` does; swap; load; uptime; CPU shares as the change of each column over the change of the sum, which cancels the tick rate and correctly ignores the guest columns that the kernel already counts inside user and nice; context switches; swap-in and swap-out in pages; filesystem used percent as `df` computes it (used over used plus available, so reserved blocks are excluded); inode percent; disk throughput with 512-byte sectors; disk latency from the read and write time fields; queue depth from the weighted time; PSI averages; TCP established, retransmit, reset and error counters; cgroup `memory.current`, `memory.events`, `cpu.stat` and `cpu.max` ratios.

| ID | Finding | Why it matters | Severity | Evidence | Fix |
|---|---|---|---|---|---|
| MC-1 | Rates divide by the difference of wall-clock timestamps, and one timestamp is taken per round and shared by every collector. A clock step corrupts the rates of that round. A step backwards makes the store reject every series as out of order until the clock catches up | Silent wrong values, and a blind period after an NTP correction or a VM resume | Medium | audit, code (`rate.rs`, `telemetry/time.rs`, `event-engine/series.rs`) | Carry a monotonic instant taken at each read for the interval, and keep the wall clock for the record timestamp only. Test with a step of an hour |
| MC-2 | The `cgroup="self"` label is built from the path after `0::` in `/proc/self/cgroup`. In a private cgroup namespace that path is `/`, so `self` resolves to the host root and reports the whole host's CPU as the agent's own. Memory and pids series are absent at the root, and PSI `full` is a kernel zero. The documents promise the agent's own cgroup | A wrong attribution in exactly the container deployments that the project targets | High for containers | audit, code (`cgroup.rs`), doc ([cgroup namespaces](https://man7.org/linux/man-pages/man7/cgroup_namespaces.7.html)) | When the relative path is empty, label it `root` or skip it, say so in the status, and document `paths` |
| MC-3 | The filesystem collector applies `max_mounts` before measuring, and skips a mount whose `statvfs` fails without a trace. Unreadable mounts use up the cap, and overlay mounts repeat their upper filesystem | Real filesystems can be starved of their slot by mounts that cannot be read | Medium | audit, code (`filesystem.rs`) | Cap the number of measured mounts, count skips and report them |
| MC-4 | `net.tcp_retransmit_percent` divides retransmitted segments by all segments sent, which include pure acknowledgements, and has no volume floor. One retransmit in ten segments reads 10%, the critical level of the default rule, so a nearly idle host can raise a critical finding | A false positive that the default rules can produce | Medium | audit, code (`tcp.rs`, `observers/defaults.rs`), doc ([RFC 2012](https://www.rfc-editor.org/rfc/rfc2012.txt)) | Use the first-time data segment counter from `TcpExt` as the denominator and emit only above a minimum number of segments per interval |
| MC-5 | The disk time fields are 32 bit in the kernel's output and wrap after about 50 days of cumulative time. A wrap makes the whole device skip one interval, because any decrease discards all its metrics | A gap, not a wrong value | Low to medium | audit, doc (kernel `diskstats_show`), code (`disk.rs`) | Use modular differences for the four time fields, and treat a reset only when the operation counts decrease |
| MC-6 | `pressure.full_*{resource="cpu"}` is emitted as a constant zero. The kernel documents CPU `full` as undefined at the system level and prints zeros only for compatibility | A fabricated measurement, which is the thing the project says it never does | Low to medium | run, doc ([PSI](https://docs.kernel.org/accounting/psi.html)), code (`pressure.rs`) | Do not emit it. Part of [ADR 0011](adr/0011-explicit-data-quality-and-capability-registry.md) |
| MC-7 | The default exhaustion rules, such as the filesystem one, raise a warning up to 24 hours ahead and a critical finding within 4 hours, from a regression over a window of 180 points, which is 30 minutes at the default 10 second interval. They require an R squared of 0.9 over that window | A horizon 8 to 48 times longer than the evidence. The output is a number with no demonstrated skill | Medium | code (`observers/forecast.rs`, `defaults.rs`) | Add history tiers for the long horizon (DM-7), and measure the lead time and false alarms in experiment E5 before keeping the horizons |
| MC-8 | A CPU round is dropped when any column of `/proc/stat` decreases. The kernel documents that idle and iowait can go backwards. None was seen in 794 polls | One lost round, and rarely | Low | audit, code (`cpu.rs`) | Saturate the idle and iowait differences per column |
| MC-9 | The cgroup working set uses zero when `inactive_file` is missing, which turns it into `memory.current`. That value feeds the near-limit rules | An overstatement of up to the page cache size | Low | audit, code (`cgroup.rs`) | Omit the working set and its percentage |
| MC-10 | `kernel.file_handles_percent` is about zero when `file-max` is unlimited, so its rule can never fire. `agent.open_files` counts its own directory descriptor, so it is one too high. When the tick rate is missing the code falls back to one, which makes `agent.cpu_percent` 100 times too high | Three small wrong values | Low | audit, code (`limits.rs`, `process.rs`) | Omit when the maximum is unlimited, subtract one, omit when the tick rate is zero |
| MC-11 | `CurrEstab` is printed unsigned from per-CPU sums, so a transient negative sum can read as an enormous number | A rare absurd value | Low | audit, doc (kernel `tcp4_seq_show`), code (`tcp.rs`) | Reject values above the signed range |
| MC-12 | `MemAvailable` is mandatory, so kernels that lack it lose total and swap as well | Only old kernels | Low | audit, code (`memory.rs`) | Make it optional with an explicit capability state |
| MC-13 | Scope is not stated. In a container, load, task counts, vmstat, PSI and meminfo are host-wide unless virtualized, connection tracking is per network namespace, and `cpu.cores` and `load.per_core_1m` count host CPUs and not the cgroup quota | A reader can attribute a host number to a workload | Info | audit | Say it in the metric catalog, and add quota-aware variants where it matters |
| MC-14 | Input hygiene: pressure values are not range checked, one malformed file aborts its siblings in two collectors, reads have no size cap and a `statvfs` value with the top bit set saturates where `df` treats it as negative | Robustness | Info | audit | Covered by the fuzz targets of TE-1 |

**Resolution on the M0 branch.** MC-1 is fixed: rates use a monotonic interval, and the store accepts a backwards step of more than a second as an interruption. MC-2 is fixed differently from the proposal: the kernel's own marker, the absence of `cgroup.events` at the root, separates the host root, labelled `root`, from a container's own tree, which stays `self`. MC-3 and SC-1 are fixed for the filesystem collector, with a per-mount deadline, a cap on measured mounts and counted skips; other reads have no deadline. MC-4, MC-5, MC-6 and MC-8 to MC-12 are fixed, each with a regression test. MC-14 is fixed for read size, percentage ranges, sibling isolation and the `statvfs` sign, and a seeded damaged-file test found one more defect, a non-finite load average. MC-13 is documented in [Observability](observability.md#what-the-values-mean). MC-7 is open until experiment E5.

**How missing data is represented today.** A source that is absent, denied or unsupported produces no samples and marks the collector unavailable or degraded. An optional sub-source is silently omitted and the collector stays healthy. Malformed content fails the whole round of that collector. Insufficient history, a counter reset and a zero interval all omit the metric, and no state says which of these happened. The values that could be mistaken for measurements are MC-2, MC-6, MC-9, MC-10 and MC-11. The honest state vocabulary of ADR 0011 replaces all of this.

## Prioritized list

**P0: do before building on top.**

1. DM-1 to DM-4: data quality states, the capability registry, the versioned record.
2. SC-1 and SC-3: read deadlines and bounded sinks, so that one slow thing cannot stop the agent.
3. MC-1, MC-2, MC-3, MC-4 and MC-6: the defects that produce wrong or fabricated values in real deployments.
4. TE-1, TE-3 and TE-4: parser fuzzing, an overhead benchmark in CI, and the recorder, replay and baselines, without which no later claim can be tested.
5. AR-4, TL-1, TL-2 and TL-4: no tool, sandbox or action exists until the policy engine, the audit record and the security test suite do.

**P1: the core of the goal.** Process and cgroup attribution (PC-1, PC-2), pressure totals (PC-3), memory and network counters (PC-4, PC-5), the kernel log (PC-7), events (PC-9), adaptive schedules, the governor and tiers (SC-2, SC-4, DM-6, DM-7), entities and the graph (EN-1, EN-2, EN-4), the feature specification and the first trained models (IN-1 to IN-3, IN-5, IN-7), probes and host agents (CG-1 to CG-4, PC-10), the Hub and escalation (HB-1, CG-5), the provider layer, the harness and the Coder (AR-1 to AR-3, AR-6, CD-1 to CD-4).

**P2 and P3.** Hardware health, the unit bus, RAID, per-core CPU, MCP, the Console, an OpenTelemetry sink and an optional eBPF pack. These wait for evidence from experiments E2 and E8 that they earn their cost.

## What stays

The plan preserves what works and changes it only where a gap requires it.

| Component | Kept as it is | Extended | Replaced |
|---|---|---|---|
| `telemetry` | Metric, label, series key, time, unit and duration types | Quality states, versioned record, evidence identifiers | |
| `event-engine` | Ring buffers and windows | Tiers, quotas, window results that carry their state | The global first-come cap |
| `collectors` | The 13 parsers, the rate tracker and the set with health and backoff | Deadlines, a capability registry, more sources, event sources | The shared per-round timestamp, and the fixes of Metric correctness |
| `observers` | Evaluators, hysteresis, incident tracking, the model observer | Handling of every data state, richer findings | |
| `models` | The pack format, integrity checks, memory budget and dense network | More architectures, the feature specification, several outputs | |
| `agent` | Composition, status file, configuration | Governor, per-source schedules, bounded queues | The single synchronous tick |
| `cli` | All existing commands | `init`, which exists for today's settings and grows with the providers, then provider and agent configuration, probes, audit | |
| `cloud` | Everything | | |
| Documentation | Everything | The terms below | |

**Terminology.** The earlier documents use "micro-agent" for what are models in this plan, so the documents call them Nano models and reserve "agent" for components with goals, memory and bounded actions ([ADR 0010](adr/0010-principles-for-autonomous-operation.md)). The context packet of the [architecture](architecture.md#example-context-packet) is the case file of the [autonomy design](autonomy.md#escalation-to-the-reasoner). The Verifier of [Models](models.md), which classifies the risk of an action, becomes one input to the Verifier pipeline of the [agent runtime](agent-runtime.md#agents-and-roles).

## Risks of the plan

| Risk | What it would look like | Mitigation |
|---|---|---|
| Scope | The perception layer grows faster than its evidence | Every signal group must pass experiment E2 on marginal value, and the budgets are enforced from M1 |
| Overhead creep | The 100 MiB and 1% envelope is exceeded by small additions | The governor, per-source cost classes and a CI overhead gate |
| Models that do not beat the baselines | The Nano models add cost and no value | The acceptance criteria are written first and an unsuccessful model does not ship ([research plan](research-plan.md#principles)) |
| Evaluation on the Lab only | Results that do not transfer | A sealed split, a held-out environment and a stated threat to validity |
| Provider terms | Trajectories from a commercial model cannot be used for training | Every trajectory is tagged with its terms and the pipeline excludes the forbidden ones |
| Sandbox escape | Code from an untrusted repository reaches the host | Backend by risk, escape test suites, no network and no credentials by default |
| Prompt injection | Evidence steers a model | Capability limits and validation in code, as the [threat model](threat-model.md) argues. Detection is not relied on |
| Maintenance load | Two planes and an executor are a lot for a small team | Crates appear only when their milestone starts, and the first catalog of actions is empty |

## From gaps to the plan

The [roadmap](roadmap.md) groups these gaps into two tracks. M0 to M10 build the host plane and its research evidence, and I0 to I9 build the intelligence and execution planes. [Modules](modules.md) says where the new code lives and what may depend on what, and the [research plan](research-plan.md) holds the experiments that decide what ships. Nothing in that plan is started until the plan is approved.
