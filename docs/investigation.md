# Investigation

> Implemented in the repository, off by default, and measured only on fixtures and one development machine. This page describes what runs when an incident opens, what it may read, what it writes and what it has not shown. A language model that reads the finished case file is [the Reasoner](#the-reasoner), built behind its own cargo feature and described below. No model chooses the probes of the investigation itself: that stays Conceptual and belongs to the [agent runtime](agent-runtime.md).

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

## The Reasoner

The Reasoner reads a finished case file with a language model and returns either a diagnosis in which every claim was checked in code, or an escalation record that says what was tried and why the session stopped. A diagnosis that failed a check is never returned as a success. It is the crate `sysora-reasoner`, a role of the [harness](agent-runtime.md#implementation-status), and [`sysora reason`](cli.md#reason) runs it. The host agent does not link it, the harness or a provider, and a test fails if its dependency closure changes. The decisions are in [ADR 0055](adr/0055-the-reasoner-is-a-harness-role-over-the-case-file.md), [ADR 0056](adr/0056-a-diagnosis-is-claims-that-are-checked-and-a-failure-is-an-escalation.md), [ADR 0057](adr/0057-the-model-bridge-discovers-capabilities-and-fails-closed.md) and [ADR 0058](adr/0058-diagnoses-are-scored-on-recorded-lab-runs-against-two-baselines.md).

### What the model sees and may do

The case file becomes a bounded, deterministic context: the same case file gives the same text. Each item has a stable evidence id (`fact:<name>`, `probe:<n>`, `case:summary`, `scope:<kind>`), and the text that came from the host or from logs is cleaned, redacted and placed between two tags that the instructions name as data. If the context does not fit the budget at its lowest level of detail, the session does not start and nothing is sent.

The model has two tools. `case.read` pages through the hypotheses, facts, probes and limitations of the case file. `probe.run` runs one local, read-only probe of [the list above](#the-probes) on this host and returns its facts as evidence with an id of its own (`run:<n>`). An allowance caps the probes the model may run (12), their total cost (40), the most expensive class (C2), whether sensitive probes are allowed (no) and the CPU time they may use. The probe runner is the one of the investigation, so its time and size limits apply. Every call goes through the operator policy and the audit chain.

### How an answer is checked

The model ends with one JSON object (schema 1, at most 4,000 bytes): a summary, a confidence, one to four ranked hypotheses with their supporting and contradicting evidence ids, falsifiers, quoted numbers, what is unknown and what was not examined. The mechanism must be one of the twelve. `DiagnosisVerifier` then runs these checks, and one failure fails the answer:

| Check | What it requires |
|---|---|
| `schema`, `citations` | The answer fits the schema, and it cites evidence |
| `citation` | Every cited id was observed: it is in the case file or came from a probe the model ran. A probe that only a check ran cannot be cited |
| `support`, `contradict` | A supporting id carries a fact that the likelihood table says supports the mechanism and none that contradicts it, and a contradicting id carries one that contradicts it |
| `grounding` | The leading hypothesis cites at least one supporting fact |
| `quote` | A quoted number is in the evidence it names, within 0.5% (or 0.005 for values under 1) |
| `falsifier` | The leading hypothesis offers one, when probes are allowed, and each falsifier is run |

A falsifier says: if this hypothesis is right, this probe shows this fact. It is run on the host through the harness, as the role `verifier`, so it goes through the same registry, policy and audit as the model's own calls. If the probe shows the opposite, the leading hypothesis is contradicted and the answer fails. A contradicted alternative loses belief and the answer can still pass. If the probe cannot run or cannot observe the fact, the check is inconclusive, which is not a pass.

Beliefs are revised in code. A contradicted hypothesis loses belief by a factor taken from the likelihood table, and no confirmation raises it. The confidence in the report is computed from the revised belief and is at most the confidence the model stated. It is capped at low when no falsifier of the leading hypothesis held. An answer whose leading mechanism is `undetermined` passes its checks and is still an escalation, because it is not a diagnosis.

### Escalation

The session ends in one of three states: `verified`, `escalated` or `cancelled`. An escalation has a reason (`budget_steps`, `budget_tool_calls`, `budget_tokens`, `budget_wall_time`, `budget_tool_cost`, `model_unreachable`, `model_unauthorized`, `model_refused`, `model_rejected`, `egress_refused`, `context_does_not_fit`, `answer_invalid`, `verification_failed`, `verification_inconclusive`, `repeated_calls`, `undetermined`, `needs_approval` or `internal`), the failed checks of every attempt, what was tried, the tokens and time spent and, when there is one, the diagnosis that failed with a flag that says it is unverified. A refused answer is sent back for repair up to the bounds of the session. A provider that is missing, unreachable, unauthorized or that refuses, a context that does not fit and an answer that stays invalid are escalations, never an empty success.

### The model bridge

`GatewayModel` adapts the [provider layer](agent-runtime.md#model-providers) to the harness. Before the session it asks every target of the role, the provider and its fallbacks, what it supports, and picks one mode that all of them can serve: native tool calls (`tools`), constrained JSON output (`json_constrained`) or JSON requested in the prompt (`json_prompted`). The report says which ran. Token budgets come from the limits of the provider, a reply is cut at 16 KiB and counted, and cutoffs, refusals, fallbacks and protocol violations are counted in the report. The limit of calls in flight is the `max_concurrent` of the provider, and a call over it fails as busy. With no provider configured nothing is sent.

### What was checked

- **Tests of the crate** with a scripted provider: a verified session, the checks that fail one by one, a probe that contradicts the leading hypothesis and lowers its belief, a refused answer that is repaired, one that never becomes valid, the three modes, an undetermined answer, the budgets of steps, tool calls, tokens and probes, repeated calls, an unreachable, refusing and unauthorized provider, a cut-off reply, garbage, a reply of 3 MiB, a provider that never answers or ignores its timeout, cancellation, a context that does not fit, a hostile case file and a hostile tool result. They also check that the secrets of the case do not leave in a request.
- **Mutation checks** of the crate: `scripts/reasoner-mutations.sh` breaks one rule at a time in the context builder, the schema check, the citation and support checks, the escalation rules and the allowances, and requires a named test to fail. The table, `crates/reasoner/mutations.tsv`, holds 22 changes: 3 in the context builder, 5 in the schema check, 4 in the citation, support and quote checks, 3 in falsification and belief revision, and 7 in the escalation rules, the allowances and the exit codes. Each was applied to a copy of the tree, the tests of the crate ran, and the change counts as caught only when a test that the table names failed. All 22 were caught by the test that the table names, in one full run of the table on the final tree. The first run, before the tests were completed, had found two changes that no test noticed, the check of the size of an answer and the check that a falsifier predicts a fact that its probe can observe, and each now has a test. Two changes made the tests hang, so the tests that can block give up after a deadline. The checks run on request and are not part of the quality gate, because the script rewrites source files in place; the full table took about three minutes on the development host with a warm build cache.
- **The evaluation** on small synthetic Lab runs with known answers: a group at its memory limit, a fault outside the vocabulary, a control, a fault that the key does not list, a run in which the agent raised nothing, a finding of a known condition that must not open the case, and a case that is not confident. The tests check the verdicts and the counts, that the scores are the same on every run, that no path or label of a recording reaches the report, and, with a scripted provider, that a checked diagnosis is scored, that one with an unsupported claim is an escalation, and that a provider that is down or answers nonsense is recorded as such.
- **The command line** against a local HTTP server that plays the provider: a checked diagnosis ends with exit code 0, an unreachable provider and nonsense with 3, and a missing provider with 1.

**Verify.** No test used a hosted model or a real local model, so nothing here says how often a real model passes the checks, how often it is right, or how it reacts to a hostile case file. Probes in the tests read a fake host tree that the test writes into a temporary directory. The [first numbers](evaluation.md#e10-the-reasoner-against-injected-faults) are for the two baselines that need no model.

### Not built

- **Probing other hosts from the Hub.** `sysora reason` runs probes on the host where it runs. A case file from another host can be read and reasoned about, and the probes would describe the wrong host, so the report of such a session is not evidence about that host. A remote probe needs the Hub, a per-host authority and an audit across the two, and none exists.
- **Actions.** The Reasoner proposes no typed action and runs no executor action.
- **Any measured accuracy of a model.** See [Evaluating a detector](evaluation.md#e10-the-reasoner-against-injected-faults).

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
- **A model that chooses probes while the investigation runs**, and the investigator and the cartographer as separate agents with their own budgets. The [Reasoner](#the-reasoner) reads the case file afterwards and may run probes of its own. The sentinel, which opens the investigation, and the scope building are minimal.
- **Calibration.** The likelihood table is not fitted to real incidents, and the facts read counters once, not their rates.
- **Variation of the hypothesis set**, which E9 asks for.
- **Measurement on a production host** of the scan, the graph and the probes, and of the real cost of the probes of classes C2 and C3. `smaps_rollup` took about 12 ms for one large process on the development machine, and the scan stops reading it for a while when it is slow.
- **Exposure of the probes** to an MCP server. The Reasoner exposes them to a model through the harness, on the local host only.
- **Decoupling of the process scan from the agent's own files.** The scan ends early if `/proc/self` cannot be read.
- **Mutation checks** of the identity and the budget tests were not run.
