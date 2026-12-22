# Investigation

> Implemented in the repository, off by default, and measured only on fixtures and one development machine. This page describes what runs when an incident opens, what it may read, what it writes and what it has not shown. It does not describe a language-model investigator: that part belongs to the [agent runtime](agent-runtime.md) and is Conceptual.

An incident says that a symptom persists. The investigation asks which mechanism of the operating system explains it, by reading a few more files, one probe at a time, within a budget. It is a loop of three parts.

## The parts

| Part | Crate | What it does |
|---|---|---|
| Entity graph | `sysora-graph` | Holds the processes, cgroups, mounts, files and sockets that the scans report, and the edges between them, with their provenance and completeness. See [the process scan](observability.md#the-process-scan) and [ADR 0028](adr/0028-entity-graph-and-attribution.md). |
| Probes | `sysora-probes` | Sixteen typed, read-only reads with a cost class, a risk class, a time limit and a byte limit. See [ADR 0029](adr/0029-typed-read-only-probes-on-a-recording-filesystem-handle.md). |
| Cognition | `sysora-cognition` | Hypotheses, the blackboard, the policy that chooses the next probe, the budgets and the case file. See [ADR 0030](adr/0030-investigation-by-information-gain-over-generic-mechanisms.md). |

The agent module `crates/agent/src/investigation.rs` connects them to `Agent::tick`: it feeds the scans of the round to the graph, opens an investigation for each new open incident of warning severity or worse (at most `max_concurrent`), advances each one by one step per round and writes the case file when one ends.

## Turning it on

It needs three switches, and `sysora config check` refuses the last without the other two:

```toml
[collectors.process]
scan = true

[graph]
enabled = true

[investigation]
enabled = true
```

The keys are in [configuration](configuration.md#graph). With the default configuration nothing of this runs and no memory is spent on it.

## The probes

| Probe | Reads | Cost | Risk |
|---|---|---|---|
| `status`, `io`, `limits` | One process: status, I/O counters, limits | C0 | read only |
| `fd_summary` | One process: the descriptor table, counted by kind | C2 | sensitive |
| `smaps_rollup` | One process: proportional set size | C3 | read only |
| `stack`, `mountinfo` | One process: kernel stack, mount table | C1 | sensitive |
| `cgroup_stats` | One cgroup: memory, CPU, I/O, pids and their pressure | C1 | read only |
| `host_pressure`, `host_memory`, `host_limits`, `disk_activity` | Pressure files, memory, file handle and connection tracking limits, device counters | C0 | read only |
| `filesystem` | Space and inodes of one mount | C1 | read only |
| `top_entities` | The busiest processes by a family, read from the process table | C2 | read only |
| `socket_owners` | Which processes own which sockets | C3 | sensitive |
| `log_tail` | The last bytes of a file that `log_files` lists | C1 | sensitive |

A probe that is in the sensitive class does not run unless `allow_sensitive = true`. The cost classes are the author's assignment, not a measurement, see [What is not built](#what-is-not-built).

Every result is in one of five states: observed, denied, absent, raced (the process changed during the read) and truncated. Only an observed or truncated result can produce evidence. A denied, absent or raced read is recorded in the case file as such.

## The loop

1. The **scope** is built from the incident: the cgroup of the process or mount that the incident names, the top memory consumer of the scan and the two fullest mounts. The scope comes from the graph and from series, not from a table of applications.
2. The **candidates** are the probes that apply to the scope, in a fixed order.
3. Each round, the **policy** picks the candidate whose expected reduction of the uncertainty about the mechanism, divided by its cost weight, is the largest. The cost weights are 1, 2, 5 and 20 for C0 to C3.
4. The probe runs, its result becomes facts, and the belief over the twelve mechanisms is updated by Bayes' rule from a uniform prior.
5. It stops when one mechanism reaches 0.85, when the best gain per cost is under 0.002, when no candidate is left, or when a budget ends. It then writes the case file, and `undetermined` is a valid answer.

The mechanisms are: memory limit of a cgroup, global memory reclaim, run queue saturation, CPU throttling, device saturation, cgroup I/O throttling, descriptor exhaustion, pid exhaustion, disk space, inode exhaustion, connection tracking exhaustion, and undetermined. The likelihood table that links facts to mechanisms is written by hand, has a version number, and is not calibrated on real incidents.

## Budgets

| Limit | Default | Ceiling |
|---|---|---|
| One probe | 250 ms | 250 ms |
| CPU time of one investigation (thread CPU clock) | 2 s | 2 s |
| Wall time of one investigation | 60 s | 60 s |
| Share of one core | 10% | 10% |
| Probes per investigation | 32 | 64 |
| Investigations at once | 2 | 2 |
| Case file | at most 64 KiB, at most 64 logged probes | fixed |

The share is kept by waiting between probes: when the CPU spent exceeds the share of the elapsed time, the step answers wait and the next round tries again.

## The case file

When an investigation ends, the agent writes `case-<incident id>-<n>.json` in `investigation.cases_dir`, through a temporary file and a rename. It holds the schema version, the incident, the stop reason, the beliefs, the hypotheses with their supporting and contradicting evidence and falsifying probes, and the log of probes with their state, time and provenance. Only the newest `max_cases` files named `case-*.json` are kept. [`sysora incidents <ID>`](cli.md#incidents) prints one `case` line for each file of the incident, and its JSON output has an `investigations` array when there are any.

## Security

The module reads only. Its filesystem handle has five operations, none writes or executes, and a test checks the source of the crate for others. A request is a closed enum without commands or free paths, and cgroup paths are validated. The agent writes only its case files, in the directory that you set. Logs and files that probes read are untrusted: their size and time are bounded, they are parsed and never executed, and the log tail is in the sensitive class and off by default. See [security](security.md).

## What was measured

All of it on fixtures that the same author wrote, so it shows that the parts are consistent, not that they are right on real hosts.

- **Observed edges (E8).** On 12 generated hosts with 30 to 150 processes, recall 1.00 and precision 1.00 for parent, cgroup membership and socket ownership edges, also when a fifth of the descriptor directories were denied and pids were reused. Details are in [ADR 0028](adr/0028-entity-graph-and-attribution.md).
- **Memory of the graph.** About 19.6 MiB at 19,587 entities and 98,884 edges, against the 24 MiB budget.
- **Scan time.** On one loaded development machine with about 440 processes, a default pass took 50 to 60 ms, which is the time budget. The scan is not measured on a production host.
- **Policies (E9).** 144 generated hosts, 12 mechanisms, 12 seeds each:

| Policy | Accuracy | Mean probe calls | Mean CPU per investigation |
|---|---|---|---|
| Information gain per cost | 0.875 | 5.75 | 3.0 ms |
| Fixed order | 0.889 | 6.42 | 0.78 ms |
| Random order | 0.882 | 7.07 | 0.88 ms |
| Run everything | 0.889 | 8.0 | 0.96 ms |

**The E9 criterion is not met.** The accuracy is 98.4% of run everything, which passes the 90% mark, but the calls are 72% of it (the criterion asks for half or less), the CPU time is about 3.1 times its (the criterion asks for 40% or less), and the paired difference against the fixed order, -0.014 with an interval of -0.035 to 0.0, and against random order, -0.007 with -0.035 to 0.014, shows no gain. The computation of the expected gain costs more than the cheap probes that it saves. No probe ran outside its budget or its risk class. The test `crates/cognition/tests/e9.rs` asserts this outcome, so improving it forces this page to change. The policy therefore ships, off, as an option and not as the proven better choice.

## What is not built

- **Inferred edges.** The graph can hold them apart from observed edges, but nothing produces them, so there was no comparison with a correlation baseline and `max_inferred_edges` has no effect today.
- **An aggregate for the processes outside the top K.** The scan publishes the top K and no `other` series.
- **`sysora diagnose` does not show a case summary.** Only `sysora incidents <ID>` does.
- **A model that chooses probes**, the investigator and the cartographer as separate agents with their own budgets, and a Reasoner that reads the case file. The sentinel, which opens the investigation, and the scope building are minimal.
- **Calibration.** The likelihood table is not fitted to real incidents, and the facts read counters once, not their rates.
- **Variation of the hypothesis set**, which E9 asks for.
- **Measurement on a production host** of the scan, the graph and the probes, and of the real cost of the probes of classes C2 and C3. `smaps_rollup` took about 12 ms for one large process on the development machine, and the scan stops reading it for a while when it is slow.
- **Exposure of the probes** to a model, to the harness or to an MCP server.
- **Decoupling of the process scan from the agent's own files.** The scan ends early if `/proc/self` cannot be read.
- **Mutation checks** of the identity and the budget tests were not run.
