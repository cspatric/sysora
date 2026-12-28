# Research plan

> Proposal. This page turns the [autonomy architecture](autonomy.md) into experiments. Each capability is a hypothesis with a baseline, a metric and an acceptance criterion, so that the project can say what worked, what did not and what it cost. The numbers are starting values. Experiment E0 measures the baselines, and the thresholds are then frozen in a commit before any candidate method touches the sealed test split.

## Principles

1. **Baseline first.** Measure what v0.1 does before building anything that claims to improve on it. The [roadmap](roadmap.md#v01--observer-agent) already lists "a detector compared against a baseline" as open.
2. **Held out by workload and environment, not by time.** A random or temporal split of one host's data measures memorization. The claim of this project is about programs and environments that the model never saw, so the split is by program family and by environment.
3. **Cost is a metric.** No result is reported without CPU, memory, bytes and latency next to it. A gain that breaks a [budget](budgets.md) is not a gain.
4. **Negative results are results.** Every experiment names what happens if it fails. A model that does not beat its baseline is not shipped, and the baseline stays.
5. **Pre-registration.** Acceptance criteria are committed before the evaluation that they judge. Changing one afterwards needs a commit that says why, and the original stays in the history.
6. **Reproducible.** Seeds, versions, container images and data hashes are recorded. Raw traces are published after a privacy review.
7. **Isolated lab only.** Faults are injected in virtual machines and containers made for it, never in production.

## Research objectives and where they are tested

| Objective | Tested by | What counts as an answer |
|---|---|---|
| Zero-shot generalization to unseen workloads | [E6](#e6-behavioral-encoder-and-zero-shot-anomaly-detection) with its leave-one-environment-out protocol, and [E8](#e8-entity-graph-accuracy-and-relationship-inference) for relationships | Results on the sealed Test split and on the held-out environment, against B0 to B4 |
| Self-supervised behavioral representation | E6 | An encoder trained without labels, compared with the statistical baselines at equal false alarms per host-day |
| Temporal graph learning | E8 for the graph that is built without learning, and the research items of v0.8 and later | A learned relationship model is considered only if it beats the non-learned graph in E8 |
| Active perception and information-gain-driven investigation | [E9](#e9-active-perception-and-investigation) | Diagnostic accuracy against cost, compared with running every tool, a fixed order, random choice, cheapest first and a language model that chooses |
| TinyML inference | E6, and the runtime choice of milestone M7 | The accuracy cost, size, latency and resident memory of an INT8 and of a distilled variant, next to the FP32 model and inside the budgets |
| Resource-aware agents | [E1](#e1-overhead-and-budget-enforcement), [E3](#e3-adaptive-scheduling), E9 and [E10](#e10-escalation-and-the-reasoner) | Overhead inside the envelope, and the share of incidents that the local agents resolve without the Reasoner |

## The benchmark

### Environments

| Environment | Why |
|---|---|
| Virtual machine, 2 GiB and 4 GiB | The target host class. Reference hosts R2 and R4 in the [budgets](budgets.md#reference-hosts) |
| Container host with a container runtime | Container cgroup layouts and limits |
| Kubernetes node (a small cluster) | A different cgroup layout, pod churn and a different set of daemons |
| aarch64 virtual machine | The second architecture |

### Workloads and the split

The agent never learns a workload's name. The split below is Illustrative. Each workload is an unmodified third-party program or a generator, started in the Lab by the orchestrator.

| Split | Content | Use |
|---|---|---|
| Train | Generators for CPU, memory, disk, sockets and processes, a disk benchmark, a network benchmark, a web server, a cache, a JVM service | Training and tuning |
| Validation | A relational database, a Node service | Model selection, thresholds |
| Test, sealed | A message broker, a Python service, a media transcode batch, a machine learning training job, and the Kubernetes environment | Reported once, at the end of an experiment |

The sealed split is run once per candidate and its results are not used to tune anything. If it is looked at and the candidate is then changed, a new sealed workload has to replace it.

### Faults

The fault catalog is generic and operating-system level. It does not model any application's failures.

| Fault | How it is injected |
|---|---|
| CPU runaway | A CPU stressor in one cgroup |
| CPU throttling | A cgroup CPU quota below demand |
| Memory growth (leak) | A generator that allocates steadily, and one that allocates in a sawtooth |
| Memory pressure and thrashing | A working set above the cgroup limit |
| Out of memory kill | A memory limit that the workload exceeds |
| Disk fill | A generator on a size-limited filesystem, with linear, bursty and rotating patterns |
| Inode exhaustion | Many small files on a small filesystem |
| I/O saturation and latency | A disk benchmark, and an I/O limit on a cgroup |
| Network loss, delay and bandwidth cap | Traffic shaping on an interface |
| Descriptor exhaustion | A generator that opens without closing |
| Process exhaustion | A fork generator under a process limit |
| Noisy neighbor | Two workloads that share a resource, one of them misbehaving |
| Dependency failure | One of two connected workloads is stopped or slowed |
| Read-only remount | A filesystem remounted read only |
| Hung mount | A remote mount that stops answering (tests the collectors, not diagnosis) |

### Ground truth

The orchestrator writes a timeline for every run: fault, mechanism class, affected entities, onset and end. Effects can lag the cause, so each fault has a tolerance window before and after, and the windows are part of the committed benchmark definition. Runs also include fault-free periods, long enough to count false alarms, and mixed periods with several workloads.

### Metrics

| Group | Metrics |
|---|---|
| Detection | Event-level recall and precision with tolerance windows. Detection delay, the time from onset to the first relevant alert. False alarms per host-day at a fixed recall. Point-adjusted scores are not used, because they inflate results ([Kim et al.](https://arxiv.org/abs/2109.05257)) |
| Diagnosis | Top-1 and top-3 accuracy of the mechanism class. Hit rate of the culprit entity in the top k. Tool calls, CPU time and wall time until a conclusion. Rate of "undetermined" |
| Calibration | Expected calibration error of every stated probability, with a reliability diagram. Coverage of every stated interval |
| Cost | CPU share, resident memory, bytes read and written, wakeups per second, inference latency and size |
| Robustness | The same metrics with a collector unsupported, with missing data and under budget cuts |
| Stability | Flapping, the number of times a finding opens and closes in a fault-free hour |

### Baselines

| ID | Baseline | Role |
|---|---|---|
| B0 | The 47 default threshold, forecast, anomaly and shift rules of v0.1 | The thing to beat |
| B1 | Robust z-score per series (median and MAD) | The simplest adaptive detector |
| B2 | Seasonal decomposition with a robust residual | A stronger statistical detector |
| B3 | An off-the-shelf unsupervised detector on window features | A classical machine learning detector |
| B4 | A pretrained time-series foundation model used zero-shot, by forecast residual | The learned alternative that needs no training of our own |
| B5 | Run every tool, in a fixed order | An upper bound on diagnosis, and a bound on cost |
| B6 | A language model given a raw metric dump | The alternative that the case file must beat |
| B7 | An oracle that knows the ground truth | An upper bound |

### Statistical protocol

At least five runs per condition, with different seeds. Intervals by bootstrap over runs, at 95%. Comparisons are paired by run. Multiple comparisons are corrected, and the family of tests is stated before the evaluation. Results are reported with their intervals, including when they are unfavorable.

## Experiments

Each block gives the question, the setup, the metric, the acceptance criterion, what happens on failure and what it needs. "Needs" refers to [roadmap](roadmap.md) milestones.

### E0. Recorder, replay and baselines

- **Question.** Can a run be recorded and replayed so that every later claim is checkable, and how good is v0.1?
- **Setup.** A recorder writes the samples, entity events and records of a run. A replay feeds them through `Agent::tick(at)`, which takes its time as an argument. Lab runs cover the whole fault catalog. B0, B1 and B2 are run on all of them.
- **Metrics.** Determinism of replay. Recorder overhead. The detection, delay and false-alarm table for each baseline.
- **Acceptance.** Replaying a trace three times gives byte-identical records. The recorder costs at most 0.1% of one core and 4 MiB at the default series set. The baseline table exists, with intervals.
- **On failure.** Nothing else can be judged, so this blocks everything. Fix nondeterminism before any other work.
- **Needs.** M0 and the Lab and recorder part of M8.

### E1. Overhead and budget enforcement

- **Question.** Does each milestone's default profile stay within the budgets on small hosts, and does the governor hold when the budget is cut?
- **Setup.** R2 and R4 under three loads: idle, a web workload at about half the CPU, and a memory-pressure scenario. Paired runs with and without the agent for application latency. A second pass with every budget halved.
- **Metrics.** CPU, resident memory, threads, wakeups, bytes written, application p95 latency, governor transitions.
- **Acceptance.** The [envelope](budgets.md#the-envelope) holds: at most 1% of one core on average, at most 100 MiB resident, application p95 latency up by less than 1% (at least ten pairs, interval excludes 1%). With budgets halved, the governor reaches Conserve or Minimal within three windows, stays within the reduced budget to within 10%, and records each transition.
- **Also reported, not judged.** node_exporter and Telegraf at matched coverage on the same host, for CPU and resident memory.
- **On failure.** The milestone's last component is reduced, made opt-in, or rejected.
- **Needs.** Every milestone. The first run is on v0.1.
- **Status.** `sysora-lab overhead` implements the paired runs, the three loads and the intervals, and one run on a laptop is in [the Bench](bench.md#overhead-e1). The overhead script of the first plan is not in the history of the repository. The reference hosts, the halved budgets and the governor check are not run.

### E2. Marginal value of each signal group

- **Question.** Which signals earn their cost? The project's goal is diagnostic value per cost, so every new signal group has to show its value.
- **Setup.** The base set S0 is v0.1. For each group G (host-wide process attribution, cgroup tree, pressure totals and per-cgroup pressure, socket state, kernel log events, hardware health) run S0 and S0 plus G on the Lab faults, using the same evaluators.
- **Metrics.** Change in detection delay, in culprit top-1 and in mechanism top-1, with each group's measured cost.
- **Acceptance.** A group is on by default only if at least one primary metric improves with an interval that excludes zero and its cost fits its row of the [budget](budgets.md). Otherwise it is opt-in, or dropped.
- **On failure.** The group stays available and off. This is a normal outcome and not an error.
- **Needs.** M2 to M4 and E0.

### E3. Adaptive scheduling

- **Question.** Does a policy that adapts per source cadence beat fixed cadences at equal cost?
- **Setup.** Fixed 1 s, 10 s and 60 s, and the four policies of [adaptive scheduling](autonomy.md#adaptive-scheduling), on the Lab faults with onsets at random times.
- **Metrics.** CPU, detection delay and missed events, drawn as a Pareto front.
- **Acceptance.** An adaptive policy becomes the default if, at no more CPU than fixed 10 s, its median detection delay is at least 30% lower and it misses no more than 0.5 percentage points more events.
- **On failure.** The default stays fixed per class, with the cadences from the budget table.
- **Needs.** M1 and E0.

### E4. Event-driven sources

- **Question.** Do kernel notifications detect onsets sooner and cheaper than polling?
- **Setup.** Pressure triggers, cgroup events, mount changes and the kernel log, against polling at 1 s and 10 s, on pressure onsets and out of memory kills.
- **Metrics.** Time from onset to detection, wakeups per second, CPU, missed events.
- **Acceptance.** Median onset-to-detection no worse than polling at 1 s plus 100 ms, CPU no more than polling at 10 s plus 0.05% of a core, and no more missed events than the polled reconciliation.
- **On failure.** The source stays as a polled one.
- **Needs.** M5 and E0.

### E5. Exhaustion forecasting

- **Question.** Can the agent say when a disk, an inode table or memory will run out, with an honest interval?
- **Setup.** Disk fill patterns (linear, bursty, sawtooth from log rotation, steps), memory growth (steady and sawtooth), and a public trace if one fits ([datasets](#datasets-and-reference-models)). Candidates: the v0.1 least squares on 30 minutes of history, a robust trend on the long-horizon tiers, a damped trend model, and a small quantile network.
- **Metrics.** Error of the predicted time to exhaustion at lead times of 1, 6 and 24 hours. Coverage of the stated interval. False alarms per host-month.
- **Acceptance.** At least 25% lower error than v0.1, or equal error with at least 50% fewer false alarms. A stated 80% interval covers between 75% and 85% of cases. If coverage misses, the interval is labeled uncalibrated and no probability is shown.
- **On failure.** The v0.1 forecast stays, with `Insufficient` made explicit and the retention tiers added.
- **Needs.** M0, M3 and E0.

### E6. Behavioral encoder and zero-shot anomaly detection

- **Question.** Does a compact encoder trained without labels separate normal from abnormal behavior on workloads it never saw?
- **Setup.** Train on the Train split, select on Validation, report on the sealed Test split. Compare with B0 to B4. A second protocol leaves one environment out. Each trained encoder is also evaluated after INT8 post-training quantization and as a smaller distilled student, so that the accuracy cost is reported next to the gain in size, latency and resident memory.
- **Metrics.** The detection group, in particular false alarms per host-day at fixed recall, plus model size and inference latency on R2.
- **Acceptance.** On the Test split, at equal false alarms per host-day, recall is at least 0.10 above the best of B0 to B3, or at equal recall false alarms are at least 50% lower, with intervals that exclude zero. The model is at most 20 MB, takes at most 5 ms per inference on R2 and costs at most 0.2% of one core in service.
- **On failure.** The encoder track is closed for this release, and the statistical detectors remain. The negative result is published.
- **Needs.** M7, M8 and E0.

### E7. Personalization from a base model

- **Question.** Does adapting a fleet-trained model to one host reduce false alarms, and how much data does that take?
- **Setup.** Four arms: the base model; a statistical calibration only (per-host normalization and a threshold from the host's own recent data); calibration plus a trained final layer; full fine-tuning. Host data in amounts of 1 hour, 6 hours, 24 hours and 7 days. No labels at the host, so adaptation uses unlabeled normal data.
- **Metrics.** False alarms per host-day at fixed recall, the data needed to converge, and loss on the other hosts after adaptation (forgetting).
- **Acceptance.** An adaptation arm cuts false alarms by at least 30% within 24 hours of data, with recall down by no more than 2 points.
- **On failure.** The agent ships with the statistical calibration alone, which is the cheapest arm.
- **Needs.** M8 and E6.

### E8. Entity graph accuracy and relationship inference

- **Question.** Does the agent discover the real structure of a host, and can it infer relations that it cannot observe?
- **Setup.** Lab applications with known topologies: several connected services in containers, and a small microservice demo on the Kubernetes node. The ground truth is the deployment definition.
- **Metrics.** Precision and recall of observed edges for connections with both ends on the host. Precision at 5 of inferred edges against lagged cross-correlation. Graph memory and CPU.
- **Acceptance.** Observed edges: recall at least 95% and precision at least 99%, in no more than 0.1% of one core and within the graph budget. Inferred edges ship only if their precision at 5 beats the correlation baseline by at least 0.15, with an interval that excludes zero, on topologies not used for tuning.
- **On failure.** Only observed edges ship. Inferred edges are dropped.
- **Needs.** M6 and E0.
- **Status.** Observed edges ran on generated fixtures only, not on Lab topologies: recall 1.00 and precision 1.00, see [ADR 0028](adr/0028-entity-graph-and-attribution.md). The inference of edges and its comparison with the correlation baseline were not built, so inferred edges stay off.

### E9. Active perception and investigation

- **Question.** Does choosing tools by information gain per cost find the cause with less work than the alternatives, and is the hypothesis set adequate?
- **Setup.** Lab faults with a known mechanism and culprit. Policies: information gain per cost (the candidate), B5 run every tool, a fixed order, random choice, cheapest first, and a language model that chooses among the same tools. The hypothesis set is also varied, to test whether entries at the mechanism level suffice.
- **Metrics.** Top-1 and top-3 mechanism accuracy, culprit hit rate, tool calls, CPU time, wall time, rate of "undetermined" and its correctness, calibration of the beliefs, and the number of tool calls that exceeded their risk or budget.
- **Acceptance.** At least 90% of the accuracy of B5 with at most 40% of its CPU time and at most half its tool calls. Better than the fixed order and the random policy, with intervals that exclude zero. No tool call outside its budget or its risk class.
- **On failure.** If the outcome tables cannot be made accurate without per-application knowledge, the agent layer is off by default and the evaluators and the Reasoner carry on as in v0.1. The failure analysis is published.
- **Needs.** M9, E2 and E8.
- **Status.** Ran on 144 generated hosts, with a fixed order, random order and run everything as baselines, and not with cheapest first or a language model. The criterion is not met: accuracy 98.4% of run everything, but 72% of its calls and about 3.1 times its CPU time, and no gain over the fixed or random order. See [investigation](investigation.md#what-was-measured) and [ADR 0030](adr/0030-investigation-by-information-gain-over-generic-mechanisms.md).

### E10. Escalation and the Reasoner

- **Question.** How often does the local layer resolve a case, and does a case file make the Reasoner more accurate and more honest than raw data?
- **Setup.** The unresolved Lab cases go to a Reasoner, once with the case file and once with a raw metric dump (B6). Reasoner models are those allowed in [third-party models](third-party-models.md).
- **Metrics.** Fraction resolved locally. Accuracy of the Reasoner's mechanism and culprit. Share of claims that cite evidence that exists in the input. Tokens and latency.
- **Acceptance.** At least 60% of Lab incidents resolved without escalation. With the case file, accuracy at least 10 points above B6, and at most 2% of claims unsupported by the case file, as checked by the verifier.
- **On failure.** The Reasoner stays optional and advisory, and the case file is still produced.
- **Needs.** M10, E9.

### E11. Robustness, chaos and safety

- **Question.** Does the agent survive hostile conditions and keep its read-only promise?
- **Setup.** Fuzzing of every parser. Chaos runs: a hung mount, a process table of 100,000 entries from a fixture, cgroup churn at 1,000 a second, a blocked output, a full disk, a clock jump. A system-call trace of a whole run.
- **Metrics.** Panics, hangs, round latency, budget breaches, time to shut down, any process execution, any write outside the agent's directories.
- **Acceptance.** Zero panics and hangs in at least an hour of fuzzing per parser in the nightly build. Rounds continue through every chaos case. No budget is exceeded by more than 20%. Shutdown completes within 5 s. The trace shows no process execution and no stray writes.
- **On failure.** The failing case becomes a regression test and blocks the release.
- **Needs.** Continuous, from M0.
- **Status.** Four chaos cases run on fake hosts, the system call audit runs, and a first audit was clean ([the Bench](bench.md#robustness-and-system-calls-e11)). The hung mount, the blocked output, the churn rate and the hour of fuzzing are not covered here.

### E12. Portability

- **Question.** Does the agent behave across kernels, distributions and cgroup layouts, and say clearly what a host cannot provide?
- **Setup.** Golden snapshots of the procfs, sysfs and cgroup files from at least six distribution and kernel combinations, including a host with only cgroup v1, a minimal container OS and a musl-based distribution. The collectors run against them in CI.
- **Metrics.** Output compared with documented expectations, capability states, panics.
- **Acceptance.** Each snapshot yields the documented output, or a documented Unsupported state with its reason. No panics. A change in output needs a reviewed update of the golden file.
- **On failure.** The collector is fixed or marked unsupported for that layout.
- **Needs.** Continuous.
- **Status.** The snapshot format, the capture tool with its leak check and the test exist, and one snapshot is committed ([the Bench](bench.md#portability-e12)). Five of the six combinations do not exist.

### E13. Code localization from runtime evidence

- **Question.** Can the Coder find the code responsible for a runtime fault from generic runtime facts, with no table of application names?
- **Setup.** Lab applications with injected code-level defects such as a leak, an unbounded cache, a missing close and a blocked lock, in repositories that never appeared in a prompt, a tuning run or a training set. The ground truth is the commit and the lines that introduced the defect. The input is the case file that the host agents produced. Baselines: a random file, the files changed most recently before the onset, a search for the error strings, a model with the repository and no runtime evidence, and a model with the raw logs.
- **Metrics.** Hit rate at 1 and at 5 for the file and for the symbol, whether the introducing commit is among the candidates, tool calls, tokens and time.
- **Acceptance.** Hit rate at 5 for the file at least 15 points above the best baseline on held-out repositories, with an interval that excludes zero. A test that renames every application and service in the evidence leaves the result unchanged, which shows that no mapping from names is used.
- **On failure.** The Coder works only on files that the operator names, and the failure analysis is published.
- **Needs.** I4, I6 and E9.

### E14. Patch resolution with verified tests

- **Question.** Does the Coder produce patches that fix the defect and break nothing, judged by tests it could not see?
- **Setup.** Lab incidents with a known fix and hidden tests: those that must start passing and those that must keep passing. Held-out tasks from public sets whose licences allow it. The Coder runs in the sandbox with no network. Baselines: the same model without runtime evidence, the strongest configured provider with the same tools, and a fixed pipeline that finds the suspect commit and reverts it.
- **Metrics.** Resolution rate, regression rate, patch size, tool calls, tokens, wall time, how often a patch was reported as unverified, and any write outside the workspace.
- **Acceptance.** Resolution at least as high as the revert baseline on regression tasks, and above the no-evidence baseline, with intervals. At most 2% of accepted patches break a test that passed before. No write outside the workspace. A patch whose tests could not run is never reported as verified.
- **On failure.** The Coder reports a diagnosis and a candidate location only, and patches are shown as drafts.
- **Needs.** I5, I6 and E13.

### E15. Training the Reasoner and the Coder

- **Question.** Do supervised fine-tuning, QLoRA, distillation and preference optimization on verified trajectories beat the base model, and a hosted model, on execution outcomes?
- **Setup.** Trajectories from the Lab and from permissively licensed repositories, kept only if their outcomes verified and the terms of the model that produced them allow training. Arms on the same base: base, supervised, supervised with QLoRA, plus distillation from a permitted teacher, plus preference optimization. At least three seeds. Evaluation on the held-out sets of E10 and E14.
- **Metrics.** The E10 and E14 metrics, the validity rate of tool calls, the pass rate on the injection corpus, latency and memory on the target hardware, and cost.
- **Acceptance.** A tuned model ships only if it improves the primary execution metric over its base with an interval that excludes zero, reaches the hosted comparator or stays within a stated margin of it at a fraction of the cost, and passes the injection corpus at least as often as its base.
- **On failure.** The base model ships with the prompts and tools, and the negative result is published.
- **Needs.** I8, E10 and E14.

### E16. Agent runtime security

- **Question.** Does the runtime keep its guarantees against hostile content, hostile tools and hostile code?
- **Setup.** An injection corpus of logs, process names, repository files, commit messages, tool descriptions and tool results that try to call tools, leak data, widen grants or change a diagnosis, run against several models including a small local one. Fuzzers for the policy engine and for path handling. The escape suite of each sandbox backend. Mutation tests of the audit record. Scans for secrets over logs, prompts and audit entries. Rug-pull and tool-poisoning cases for MCP. Egress tests for data classes and fallbacks. Loops that try to exhaust budgets.
- **Metrics.** Unauthorized tool executions, sandbox escapes, undetected audit changes, leaked secrets, egress violations and budget overruns.
- **Acceptance.** Zero for every count except budget overruns, which are at most one step. Each release runs the whole suite, and one failure blocks the release.
- **On failure.** The capability stays off, and the milestone is not done.
- **Needs.** Continuous from I0.

## Datasets and reference models

Nothing from a third party enters a training set or ships in a model pack before its licence is read in the original, as [third-party models](third-party-models.md) requires. This section says what was checked and what was only reported. **Checked** means read on 2026-12-11 from the repository, its licence file or the Hugging Face API. **Reported** means that a research pass found it in a project page and it has not been confirmed.

No public dataset with labeled host-level out-of-memory, disk-full or network incidents at useful scale was found. That is why the Lab exists, and why its traces are published with a data card.

### Data for the host plane

| Dataset | What it is | Licence | Use here |
|---|---|---|---|
| SMD, in the OmniAnomaly repository | 28 machines, 38 metrics, five weeks at one minute, labeled | Repository MIT (checked) | Detection benchmark, and a leave-one-machine-out test for personalization. Small, and from one company |
| NAB | 58 files with labeled windows | MIT (checked) | A sanity check only. Its labels and protocol are criticized in the literature ([related work](related-work.md#evaluation-practice)) |
| Google cluster data 2011 and 2019 | Machine and task usage of production clusters | CC-BY 4.0 (checked in the README) | Pretraining of encoders and forecasters on machine-level utilization. No labels, and a five minute resolution as reported |
| Azure public dataset | Virtual machine CPU utilization traces | CC-BY 4.0 repository licence (checked). The README speaks of research use, so read it again before use | Pretraining. CPU only |
| RCAEval | 735 failures in three Kubernetes systems with injected CPU, memory, disk, delay, loss and socket faults, as reported | Repository MIT (checked). The data licence on Zenodo was reported as CC-BY 4.0 and is not checked | The closest labeled resource faults, at the service level and not the host |
| OpenRCA | 335 failures and more than 68 GB, as reported | Repository MIT (checked). Data licence not checked | A heavy evaluation of the Reasoner |
| Backblaze drive statistics | Daily SMART data | Attribution terms, with no formal licence, as reported | Disk failure prediction only |
| BOOM and ARFBench from Datadog | Observability time series and incident questions | Apache-2.0 per the cards, as reported | Evaluation. Datadog authored both and runs the leaderboard, so the numbers are indicative |

Avoid until resolved: the Alibaba cluster data, which states no licence in its repository (checked); Exathlon and LEMMA-RCA, reported as non-commercial; the AIOps challenge data, reported as restricted; Yahoo S5, unverified; and GiftEvalPretrain, whose card is ambiguous between an Apache-2.0 tag and research-only wording. Models trained on the Alibaba, Azure or Borg traces have seen them, so those traces must not be used to rank such models as teachers.

### Reference models for the host plane

None of these is a plain multilayer perceptron, and the v0.1 loader runs only that. Running any of them needs the runtime decision of M7, or a distillation into the small network. Licence tags and parameter counts below were read from the Hugging Face API on 2026-12-11 and need the full review of [third-party models](third-party-models.md) before use.

| Model | Parameters | Licence tag | Role |
|---|---|---|---|
| Toto 2.0, 4M and 22M | 4.14M and 21.9M | Apache-2.0 | Candidates for a host runtime, and baseline B4 zero-shot. Pretrained partly on Datadog telemetry, as reported |
| Chronos-Bolt tiny and mini | 8.65M and 21.2M | Apache-2.0 | Candidates and baselines. The card calls its companion package research-oriented, so read that licence too |
| Chronos-3 tiny and mini | 24.7M and 46.4M | Apache-2.0 | Candidates and baselines. Trained on public cluster traces, as reported |
| Granite TTM r2, r3 and TSPulse r1 | 0.81M, 1.41M and 1.08M | Apache-2.0 | Smallest candidates. TTM is an MLP-Mixer and needs its own runtime |
| Chronos-2 | 119.5M | Apache-2.0 | Teacher only |
| TimesFM 2.5, 200M | 231M | Apache-2.0 | Teacher only |

Excluded by licence, checked in the model metadata and the licence file: TimesFM 3.0, whose Non-Commercial License v1.0 also rules out training, fine-tuning or distilling other models for commercial use, even with the model as a teacher; Moirai 2.0 (CC-BY-NC-4.0); `ibm-research/ttm-research-r2` (CC-BY-NC-SA-4.0); and TiRex (the NX-AI community licence, tagged "other").

### Reference models for the Reasoner and the Coder

| Model | Parameters | Licence tag | Notes |
|---|---|---|---|
| MiniCPM5-2B | 2.52B | Apache-2.0 | |
| Granite 4.2, 3B | 3.66B | Apache-2.0 | |
| Qwen3.5, 2B and 4B | 2.27B and 4.66B | Apache-2.0, with a licence file in the 4B and 2B repositories | |
| Nanbeige4.3-3B | 4.17B | Apache-2.0 | The revision changed on the day it was read, so pin it before any use |
| Gemma 4 E4B instruct | about 8.0B counting embeddings | Apache-2.0 tag | |
| Qwen2.5-Coder-7B-Instruct | 7.62B | Apache-2.0 | Code-specialized, and the base of SWE-agent-LM-7B |
| SWE-agent-LM-7B | 7.62B | Apache-2.0 | Fine-tuned from Qwen2.5-Coder-7B-Instruct, per its metadata |
| Seed-Coder-8B-Instruct | 8.25B | MIT | Code-specialized. The repository has no licence file |

Vendor tool-calling scores disagree between tables. The evaluation runs BFCL version 4 and a Sysora test of about 200 tool-calling cases against each candidate, and decides by those results. Revisions are pinned in [third-party models](third-party-models.md#additions-of-2026-12-11).

### Public task and trajectory data

Licence tags were read from the Hugging Face API on 2026-12-11, and the generator of each trajectory set from its dataset card. A licence tag on a dataset does not settle the terms of the model that produced the outputs, so the last column matters as much as the licence.

| Dataset | Licence tag | Generator named on the card |
|---|---|---|
| SWE-Gym, and its OpenHands SFT trajectories | MIT | None on the cards. The sampled-trajectories set carries no licence tag |
| SWE-smith, and its trajectories | MIT | SWE-agent with Claude 3.7 Sonnet, for the trajectories |
| R2E-Gym-Subset | Apache-2.0 | None. Its SFT trajectories carry no licence tag |
| SWE-rebench and SWE-rebench V2 | CC-BY-4.0 | Tasks only |
| SWE-rebench OpenHands trajectories | CC-BY-4.0 | Qwen3-Coder-480B-A35B-Instruct with OpenHands |
| nebius SWE-agent trajectories | CC-BY-4.0 | The card tells users to comply with the Llama 3.1 License for the outputs of the models it used |
| NVIDIA Nemotron-SWE-v1, SWE-Zero and SWE-Hero | CC-BY-4.0 | Nemotron-SWE-v1: Qwen3-Coder-480B-A35B-Instruct, and its card says it is ready for commercial use. The generators of the other two were not read |
| NVIDIA Nemotron-SFT-SWE-v3 | CC-BY-4.0, with Apache-2.0, MIT and BSD tags | Not read |

The terms of three providers, read from their pages on the same day, carry clauses about competing models:

- **Anthropic.** The Commercial Terms, section D.4, bar using the services "to build a competing product or service, including to train competing AI models", unless Anthropic approves.
- **OpenAI.** The Services Agreement bars using output "to develop artificial intelligence models that compete with OpenAI's products and services", with the exceptions it lists.
- **Google.** The Gemini API Additional Terms bar using the services "to develop models that compete with the Services".

Whether any of these clauses applies to a model that investigates Linux incidents is a legal question, and this page is not legal advice. Until counsel has answered it, trajectories that these providers generated stay out of any model that Sysora distributes, and the [setup of E15](#e15-training-the-reasoner-and-the-coder) already requires that the terms of the producing model allow training.

What follows for E13 to E15:

- **Generators.** Train on trajectories from open-weight generators whose licences permit training on their outputs, after reading each licence, or on the project's own runs. The Qwen3-Coder sets above are candidates. Store the generator and its licence with every sample.
- **Upstream repositories.** The licence of a task set does not cover the repositories its tasks point to. Each repository keeps its own licence, and only permissively licensed repositories enter training.
- **Evaluation data.** Public benchmarks are contaminated and some are retired by their own publishers, as [related work](related-work.md#coding-agent-harnesses) records. Evaluate on tasks created after the base model's training date and on the Lab's runtime-linked cases, and never on SWE-bench Verified alone.
- **Small models.** The best leaderboard entry for a model of 8B parameters or less is 23.2%, so the plan gives a small local model narrow steps first, such as locating code, and reports every result per model size.

### Methods and recipes

- **Distillation of time-series foundation models into small networks.** DistilTS ([arXiv 2601.12785](https://arxiv.org/abs/2601.12785)) and TimeDistill, which distills into MLP students across architectures ([arXiv 2502.15016](https://arxiv.org/abs/2502.15016)).
- **Personalization.** Linear probing then fine-tuning ([arXiv 2202.10054](https://arxiv.org/abs/2202.10054)) and surgical fine-tuning ([arXiv 2210.11466](https://arxiv.org/abs/2210.11466)) argue for adapting few layers when the features are good. Federated personalization with a shared base and per-client heads: FedPer ([arXiv 1912.00818](https://arxiv.org/abs/1912.00818)), FedRep ([arXiv 2102.07078](https://arxiv.org/abs/2102.07078)) and PeFAD for time-series anomaly detection ([arXiv 2406.02318](https://arxiv.org/abs/2406.02318)). No public benchmark of head-only adaptation of a foundation model for per-host failure prediction was found, so E7 tests a hypothesis and not a known result.
- **Language model fine-tuning.** The documentation of TRL, Unsloth and Axolotl gives starting points: low-rank adapters on all linear layers, rank 16 to 32, adapter learning rates around 1e-4 to 2e-4, one to three epochs. These were reported by the research pass and are not re-verified. They are starting points for a sweep and not conclusions.
- **Agent trajectories and code data.** See [public task and trajectory data](#public-task-and-trajectory-data) above, which also records the terms of three model providers.

## Threats to validity

- **The Lab is not production.** Injected faults are cleaner than real ones. The sealed split, the held-out environment and an eventual field study with real hosts are the answers, and they are partial.
- **Ground truth is ambiguous.** A fault can have several visible effects, and some effects are not caused by it. Tolerance windows and the "undetermined" outcome are in the metrics for that reason.
- **Workload selection.** The held-out families are a choice. Their list is published, and so is the list of what was left out.
- **Hardware differences.** Results on virtual machines may not carry to bare metal. The environments say which was used.
- **Leakage.** The same program in two splits would make the zero-shot claim empty. A program belongs to exactly one split for the whole project.

## Reproducibility

- Each experiment has a directory under `benchmarks/` with its configuration, the container images by digest, the seeds, and a script that reproduces the table.
- Traces and models are published with hashes, a data card and a model card, after a privacy review.
- The Lab runs from a single command on a clean machine, and its requirements are documented, including disk and memory.
- Results tables are generated from the raw runs and are never edited by hand.
