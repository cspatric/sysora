# Related work

This page records what close projects do, what Sysora takes from them, where it deliberately differs, and which of its claims still have to be proven. It exists so that the design is argued against real alternatives and not against a vacuum.

## How to read this page

- **Dated.** Everything was read on 2026-12-11 from project documentation, repositories, release notes and issue trackers. Versions and numbers move.
- **Vendor figures are labeled.** A footprint or accuracy figure that a project publishes about itself is marked *vendor*. Such figures are rarely comparable, because the hardware, workload and method differ. Sysora's own numbers are on the [budgets](budgets.md) and [observability](observability.md#first-measurement) pages and are measured with a published method.
- **Licence rule.** Sysora is Apache-2.0. Code under GPL, AGPL or similar licences is not copied, and designs are taken only from documentation. A permissive licence still needs its notices kept when code is reused.
- **Not a ranking.** The projects below solve different problems. A gap in one of them is not a criticism of it.
- **How it was gathered.** A research pass read the primary sources listed under each project. The figures for models, datasets and papers on this page and in [third-party models](third-party-models.md) were re-checked against the Hugging Face and GitHub APIs and arXiv. Claims about products have not each been verified independently, so treat them as leads that a design decision must confirm.

## Where Sysora sits

| Group | Examples | What they do | Sysora's position |
|---|---|---|---|
| Host metric collectors | node_exporter, Telegraf, Datadog Agent, OpenTelemetry host metrics, Vector, Fluent Bit | Collect and ship. Judgement happens in a backend | Collects, judges and groups incidents on the host, with no scraper or account |
| Monitoring products with an agent | Netdata, Beszel, Glances, Zabbix, Checkmk, Elastic Agent, cAdvisor | Collection, dashboards and alert rules, sometimes with on-host machine learning | A smaller scope with explicit data quality, investigation and a typed path to action |
| eBPF and Kubernetes-native tools | Pixie, Coroot, Beyla, Falco, Inspektor Gadget, Parca, Kepler | Deep kernel and application visibility, usually privileged | Procfs, sysfs and cgroups first, eBPF as an optional pack |
| AI operations tools | k8sgpt, HolmesGPT, Robusta, kagent, Coroot, vendor assistants | A language model reads data from a backend or cluster and explains or acts | The model is the last step. Local components investigate first and the model receives a case file |
| Coding agents | See [the agent runtime ecosystem](#agent-runtimes-and-coding-agents) | A model edits code through tools | The Coder starts from runtime evidence and works in an isolated workspace |

## Host metric collectors

### What they collect

| Project | Licence, language | State on 2026-12-11 | Defaults |
|---|---|---|---|
| node_exporter | Apache-2.0, Go | 1.13.1 | 52 collectors default-on in the README tables, 48 of them on Linux, 30 default-off. Costly or high-cardinality ones are off: `cgroups`, `systemd`, `interrupts`, `slabinfo`, `tcpstat` |
| Telegraf | MIT, Go | 1.40.4 | Runs only the inputs listed. The directory lists 244 inputs and 68 outputs. Aggregators are statistics only |
| Datadog Agent | Apache-2.0, Go (kernel programs GPL-2.0) | 7.86.1 | The `system` check has 90 metrics and `container.*` has 48. Anomaly detection, forecasting and an AI investigator are in the paid backend |
| OpenTelemetry host metrics | Apache-2.0, Go | contrib 0.167.0 | No scraper is on by default. Twelve scrapers. Semantic conventions for host metrics are still marked development |
| Grafana Alloy | Apache-2.0, Go | 1.22.1 | Embeds node_exporter's collectors, adds reload that keeps the last good configuration |
| Vector | MPL-2.0, Rust | 0.63.0 | Ten default collectors, about 59 documented metrics, per-process CPU and memory, cgroup memory, TCP queue bytes |
| Fluent Bit | Apache-2.0, C | 5.x | A node_exporter subset of 22 collectors, plus `kmsg` (kernel log) and eBPF in an experimental state |

### What Sysora lacks against them

Ranked by diagnostic value per cost, which is the criterion of the [roadmap](roadmap.md), not by count. The "Where" column says which milestone takes the item.

| Signal | Seen in | Where |
|---|---|---|
| Network error counters: TCP listen overflows and drops, retransmission and timeout counters, UDP buffer errors, softnet drops, socket states, conntrack statistics | node_exporter defaults, Datadog, Telegraf | M4 |
| Memory beyond used and available: commit accounting, slab and unreclaimable slab, dirty and writeback, reclaim and thrashing counters | Telegraf `mem`, Datadog, Vector | M3, M4 |
| Per-process top consumers and growth | Vector, Telegraf `procstat`, Datadog | M2 |
| Automatic cgroup discovery with `memory.events`, `io.stat` and `pids` | Vector, Datadog, OpenTelemetry kubelet stats | M2 |
| Kernel log: OOM victim name, I/O and filesystem errors | Fluent Bit `kmsg`, Datadog (eBPF) | M4, M5 |
| Filesystem health: read-only detection including `emergency_ro` | node_exporter fixes after bug reports | M3 |
| Systemd failed units | Fluent Bit, node_exporter (off by default) | M4 |
| Per-CPU view and the softirq, nice and steal split | Telegraf, Datadog | M3 |
| Hardware health on bare metal: temperatures, thermal throttle, ECC, SMART and NVMe | node_exporter, Telegraf | M4 |
| Cloud network allowances such as ENA counters | Datadog, AWS documentation | M4 |

### What they teach

- **Hung kernel reads are the recurring outage.** node_exporter's `cpufreq` hang on arm64 (issue 3791) ended in HTTP 503, a stalled NFS mount stalled its filesystem collector (issue 578), and the OpenTelemetry README warns that a hard NFS mount blocks every scraper. Sysora's collectors run in sequence with `nfs` and `cifs` in the default filesystem list and no read deadline. This is the first item of the [gap analysis](gap-analysis.md#scheduling-and-resource-control).
- **Cost shapes the defaults.** Everything expensive is off by default or must be listed. Sysora's [cost classes](budgets.md#cost-classes-of-a-source) make that a rule.
- **Detection bugs hide in the details.** Read-only detection that missed super-block options, memory gauges that were 2.3% low because kilobytes were read as 1000 bytes (Vector issue 19726). Each metric needs a documented formula and a test against the kernel documentation, which is what the [correctness audit](gap-analysis.md#metric-correctness) did.
- **Unbounded buffers fail slowly.** Telegraf's disk buffer grew resident memory from 140 MB to 17.8 GB while an output rejected points (issue 17946). Every queue in Sysora has a bound and a drop policy.
- **Reload should not trade availability for freshness.** Alloy keeps the last good configuration when a reload fails.
- **Cardinality bites late.** Fluent Bit kept reporting vanished network interfaces until 5.1.2. Sysora already evicts stale series and caps their number, and [budgets](budgets.md#the-governor) adds quotas.

## Monitoring products with an agent

| Project | Licence | What matters for Sysora |
|---|---|---|
| Netdata | Agent GPL-3.0 or later, dashboards under a no-modification licence, Cloud closed | Per-second collection with automatic discovery. Per-metric machine learning with k-means (k=2), 18 models trained over 6 hours each, a new model every 3 hours. The anomaly bit is set only if every model agrees, is stored with each sample, and anomaly rates feed a node-level event. By the project's own documentation the machine learning does not change alert transitions. Cost claims are vendor figures (about 18 KB per metric, a few percent of a core at 10,000 metrics), and users report more |
| Beszel | MIT | A hub and a small Go agent, one command to enroll. Twelve host alert types. The agent does not buffer, so gaps appear when the hub is unreachable. Shared machine identifiers caused fingerprint collisions |
| Glances | LGPL-3.0 | Python, about 19 monitored statistics. An opt-in language model report that is rate limited and told not to advise actions. A read-only MCP server that is open without a password, and repeated advisories in 2026 |
| Elastic Agent and Beats | Beats Apache-2.0 outside x-pack, Agent Elastic License 2.0 | Metricbeat's system module has 19 metricsets. Agents dial a fleet server with an enrollment key. Vendor test figures of 220 to 280 MB resident |
| Zabbix | AGPL-3.0 since 7.0 | A Linux template of about 25 triggers and 68 to 76 items, thresholds as macros. Unencrypted by default. Version 8.0 adds an MCP server with per-user tokens and sensitive tools denied by default |
| Checkmk | GPL-2.0 | Discovery decides what is monitored and rules decide thresholds, with the states "undecided" and "vanished". Plain text on its agent port until a host is registered |
| cAdvisor | Apache-2.0 | 100 metrics for containers and machines. 1 second housekeeping by default, and users report 7 to 13% CPU |

What this means for the design:

- **Host-only alert packs are small.** About 25 triggers in Zabbix, about 19 in Glances, 12 in Beszel. Sysora's 47 default rules already exceed that, and the gap is rules that depend on discovered services and containers, which the [autonomy](autonomy.md) design addresses through entities and not through per-application packs.
- **Netdata's consensus idea is the closest prior art** for on-host anomaly detection: several short-memory models, an anomaly only if all agree, and ML that never alerts alone. Sysora's [observers](observers.md) follow the same safety stance, with explicit hysteresis, a baseline comparison and a stated false positive budget. The code is GPL and is not reused.
- **Transport defaults are weak across the field.** Plain text by default (Zabbix, Checkmk before registration), certificate checks skipped (Netdata streaming), SSH without host key verification (Beszel), passwords over HTTP (Glances). The Hub channel of [ADR 0003](adr/0003-self-contained-observability-stack.md) is mutually authenticated TLS, outbound from the host, with per-host revocable credentials, and identity that does not come from `/etc/machine-id` alone.
- **Resource claims have a 10x spread** between vendor figures and user reports. Sysora publishes the method and the raw runs ([experiment E1](research-plan.md#e1-overhead-and-budget-enforcement)).

## eBPF and Kubernetes-native tools

| Project | Licence, language | What matters for Sysora |
|---|---|---|
| Pixie | Apache-2.0, C++ | Per-node eBPF agent with in-cluster storage. Privileged, 1 GiB per node minimum, unsupported on serverless node types. A BPF initialization failure on a recent GKE kernel (issue 2344) |
| Coroot | Apache-2.0, Go | Deterministic root-cause analysis over a dependency graph, and the language model sees findings only, not raw telemetry. Takes PSI, throttling and delay accounting from procfs and cgroups without eBPF. Caps FQDN labels at 50 and folds the rest into an `~other` bucket |
| Beyla (OpenTelemetry eBPF instrumentation) | Apache-2.0, Go | Application metrics and spans without code changes. Missing capabilities produce a warning and the agent continues. Vendor figures of about 75 MB and 0.05% CPU at baseline |
| Falco | Apache-2.0, C++, CNCF graduated | A syscall rule engine. Documents that dropped events are normal at high rates, and treats drop counters as health |
| Inspektor Gadget | Apache-2.0 | About 46 gadgets as OCI artifacts, a self-accounting gadget for its own programs, a read-only mode for its MCP server. A security audit in 2026 found that a flood could fill a fixed ring buffer and drop other containers' events |
| Parca Agent | Apache-2.0, Go | Always-on CPU profiling. Fails to load when `kptr_restrict=2`, and a kernel panic on one distribution was reported |
| kube-state-metrics | Apache-2.0 | Object state from the API server. Labels are off unless allowlisted, and metrics carry stability tags |
| Kepler | Apache-2.0, CNCF Sandbox | Moved away from eBPF to read-only `/proc` and `/sys` because of privileges, complexity and missed short-lived processes |

What this means for the design:

- **Privileges are broad and managed clusters push back.** The eBPF agents above are privileged or request several capabilities, and serverless Kubernetes node types reject privileged workloads. Sysora's default stays unprivileged and reads procfs, sysfs and cgroups. eBPF is an optional pack behind a feature, gated on kernel version, BTF and capabilities, as `autonomy.md` already states.
- **Kernel drift is the recurring bug.** Several of these projects had issues that only appear on specific new kernels. An eBPF pack needs a kernel matrix in CI and a capability report that says plainly when it cannot load.
- **The procfs retreat is real.** Kepler dropped eBPF, and Coroot gets much of its signal from procfs and cgroups. This supports starting with the cheap interfaces and measuring what eBPF would add before paying for it ([experiment E2](research-plan.md#e2-marginal-value-of-each-signal-group)).
- **Pod identity does not need the API server.** Parca and Kepler derive it from cgroup paths or the local kubelet. Sysora's entity identity does the same, with no cluster credentials.
- **Cardinality is capped with a named overflow bucket.** Coroot, Kepler and kube-state-metrics all cap and say so. Sysora's quotas do the same, and the status reports what was folded.

## AI operations tools

| Project | Licence | Design that matters |
|---|---|---|
| k8sgpt | Apache-2.0, CNCF Sandbox | 14 deterministic analyzers, and the model is called only with an explain option. An anonymize option masks only some resource kinds. In its operator's alpha auto-remediation the model never receives write authority: the operator computes the patch, dry-runs it and rejects stale ones. A third-party review of an early version found that advice changed between runs and intermittent errors were missed |
| HolmesGPT | Apache-2.0, CNCF Sandbox | An agent loop over live Prometheus, Loki and Kubernetes data, 40 to 50 toolsets and custom tools, runbooks as "skills" selected by description. Its shell toolset uses allow and deny prefixes plus approval, and its own documentation notes that a prefix is not an egress control. Public evaluations exist. A CNCF case study reports that a 7B local model could not emit valid tool calls |
| Robusta | MIT | Rule-based enrichment and routing |
| kagent | Apache-2.0, CNCF Sandbox | Approval can gate listed MCP tools, and tools that are not listed run immediately |
| Keep | MIT outside its enterprise directory | Correlation with AI is in the paid tiers |
| mcp-grafana | Apache-2.0 | A flag disables all write tools, categories can be switched off, and queries have guardrails on size |
| Datadog Watchdog and Bits AI SRE, Dynatrace, Elastic ML, AWS | Closed | Anomaly detection needs seasonal history (Datadog documents three times the seasonal period). Dynatrace's root-cause analysis is deterministic over a topology model with an agentic layer on top |

What this means for the design:

- **Deterministic first, model last.** k8sgpt, Coroot and Dynatrace all do the work without a model and use the model to explain. [ADR 0010](adr/0010-principles-for-autonomous-operation.md) makes this a principle and the [escalation experiment](research-plan.md#e10-escalation-and-the-reasoner) measures it.
- **The model must never hold the pen.** The only design that avoids the prefix-list problem is k8sgpt's operator, where code builds the change and the model proposes. [ADR 0014](adr/0014-reasoning-separate-from-execution.md) takes that route.
- **Small local models are unreliable at tool calling today.** Evidence from HolmesGPT's own case study. The [agent runtime](agent-runtime.md#model-providers) therefore declares tool calling as a capability, supports constrained decoding where a server offers it, and the evaluation includes a local model.
- **Findings, not raw data, go to the model.** Coroot does this. The case file of the [autonomy design](autonomy.md#escalation-to-the-reasoner) does the same, with the data classes of [ADR 0015](adr/0015-model-providers-data-classes-and-egress.md).
- **MCP defaults vary from careful to open.** A read-only mode and token authentication are the careful end. Sysora's MCP server starts read only, authenticated, and with no write tools.
- **No on-host forecasting was found.** The anomaly and forecasting features of the commercial products live in their backends. Netdata is the exception for anomaly detection. This is Sysora's niche, and also the claim that needs proof.

## Evaluation practice

The detection literature is blunt about how results get inflated, and the [research plan](research-plan.md#principles) was written with it in mind.

- Wu and Keogh argue that common anomaly detection benchmarks are flawed and create an illusion of progress ([arXiv 2009.13807](https://arxiv.org/abs/2009.13807)).
- Kim and colleagues show that the point-adjust evaluation protocol inflates scores, so that even random scores can look good ([arXiv 2109.05257](https://arxiv.org/abs/2109.05257)).
- Van den Burg and Williams find that no change point detection method beat a "no change" default across their benchmark ([arXiv 2003.06222](https://arxiv.org/abs/2003.06222)).
- A meta-level analysis of online anomaly detectors compares streaming methods under a common protocol ([arXiv 2209.05899](https://arxiv.org/abs/2209.05899)).
- Large benchmark studies such as TimeEval and TSB-AD report that simple statistical methods are often competitive. These were reported by the research pass and are not re-checked here.

For root-cause analysis and agents, public benchmarks exist: RCAEval ([arXiv 2412.17015](https://arxiv.org/abs/2412.17015)), SREGym ([arXiv 2605.07161](https://arxiv.org/abs/2605.07161)), and OpenRCA, AIOpsLab and ITBench, whose published best results were low when they appeared (OpenRCA's best was 11.34% in its paper). None of them targets host-level resource faults, which is why the Lab exists.

## Patterns across the field

1. **Intelligence lives in the backend.** Collection is local and judgement is central. The exceptions are small.
2. **Privilege is the price of depth.** The deeper the visibility, the more capabilities the agent asks for, and managed platforms refuse some of them.
3. **Overhead claims are vendor-made and synthetic.** Cost follows event rate, and buffers overflow instead of applying back-pressure.
4. **Kernel interfaces fail in the field.** Hung reads, new kernel versions and odd mounts cause most of the reported bugs.
5. **Transport security is often an afterthought.** Several products default to plain text or skip verification.
6. **Model access to tools is guarded by lists.** Prefix allowlists and listed-tools-only approval are common, and both leave gaps that the designers themselves document.
7. **Supply chain practice varies.** Signed images and checksums are common, signed packages less so, and few publish a software bill of materials.

## What Sysora takes, and what it avoids

| Takes | From | Where it lands |
|---|---|---|
| Per-collector duration and success as first-class health | node_exporter, Falco, Inspektor Gadget | The collector status exists. Read deadlines and drop counters are M1 |
| Costly sources off or on demand | node_exporter, Telegraf | Cost classes in [budgets](budgets.md#cost-classes-of-a-source) |
| A capped label set with a named overflow bucket | Coroot, Kepler, kube-state-metrics | Quotas in the store ([ADR 0011](adr/0011-explicit-data-quality-and-capability-registry.md)) |
| Warn and continue on a missing capability, never fail silently | Beyla | The capability registry |
| Keep the last good configuration on a failed reload | Alloy | Configuration reload, v0.1 open item |
| Stability tags on metric names | kube-state-metrics, Alloy | The metric catalog |
| Findings, not raw samples, go to the model | Coroot | The case file |
| The code builds the change, the model proposes it | k8sgpt operator | [ADR 0014](adr/0014-reasoning-separate-from-execution.md) |
| Read-only tool servers by default | Inspektor Gadget, mcp-grafana, Netdata | The MCP server |
| Pod identity from cgroup paths | Parca, Kepler | Entities |
| A fixture replay for detectors | Vector's test command | The recorder and replay harness, M8 |
| Signed releases with provenance and a bill of materials | OpenTelemetry, Fluent Bit, Inspektor Gadget | Distribution, M10 and release |

| Avoids | Seen in |
|---|---|
| Plain text or unverified transport by default | Zabbix, Checkmk, Netdata streaming, Beszel |
| Privileged by default | Pixie, several eBPF DaemonSets |
| An unbounded buffer on a rejecting output | Telegraf |
| Command prefix lists as a security control | HolmesGPT's shell toolset |
| Write tools in a tool server that is on by default | Coroot's MCP server includes write tools, Glances' server is open |
| A fixed event buffer that one workload can flood | Inspektor Gadget audit |

## What Sysora has to prove

These are the claims where the field offers no evidence, and each maps to an experiment.

| Claim | Why it is open | Experiment |
|---|---|---|
| A 5 MiB agent with on-host judgement beats threshold-only monitoring on real faults | No public host-level benchmark with labeled resource incidents was found | E0, E2 |
| Forecasting exhaustion on the host gives useful lead time | Commercial forecasting is server-side | E5 |
| A compact encoder generalizes to workloads it never saw | The literature on per-host personalization of failure prediction is thin | E6, E7 |
| Choosing evidence by information gain per cost resolves cases cheaper than a fixed playbook | No comparable host-level system was found | E9 |
| A local first approach cuts model use without losing diagnoses | Vendor claims only | E10 |
| A small coding agent can fix runtime-linked defects with verified tests | See below | E13 to E15 |

## Agent runtimes and coding agents

This survey informs three open questions of the [agent runtime](agent-runtime.md#open-questions): how to reach many model providers, how to isolate the code that the Coder runs, and how to express policy. It decides none of them.

Versions, licences, repository status, CVE records, paper titles and dataset licences were re-read on 2026-12-11 from crates.io, GitHub, the National Vulnerability Database, arXiv and the Hugging Face API. What a harness or a sandbox does comes from its documentation, and each such statement is a lead to confirm before a design depends on it.

### Provider libraries in Rust

| Library | Licence | Reaches | Read on 2026-12-11 |
|---|---|---|---|
| `genai` | MIT OR Apache-2.0 | OpenAI, Anthropic, Gemini, Ollama, Bedrock and more | 0.7.7, and 0.8.0-alpha.1 on 2026-12-03 |
| `rig-core` | MIT | Many providers, with vector stores and an agent layer | 0.47.2 on 2026-12-02 |
| `async-openai` | MIT | OpenAI and servers with a compatible interface | 0.43.0 on 2026-11-01 |
| `ollama-rs` | MIT in the repository, a non-standard licence field on crates.io | Ollama | 0.3.7 on 2026-11-28 |
| `aws-sdk-bedrockruntime` | Apache-2.0 | Bedrock, including the Converse API | 1.160.0 on 2026-12-09 |
| `async-anthropic` | MIT | Anthropic, maintained by the community | 0.7.0 on 2026-11-30 |

- **No official Anthropic crate yet.** The Claude Platform documentation lists client SDKs for Python, TypeScript, C#, Go, Java, PHP and Ruby. The crate name `anthropic` was transferred to Anthropic: its 0.0.9 release of 2026-12-03 only marks the old unofficial SDK as deprecated and says that future versions are published by Anthropic. This can change at any time, so it is checked again when the adapter is written.
- **The same weight everywhere.** The manifests of `genai`, `async-openai` and `ollama-rs` all list `tokio`, `reqwest` and `rustls`. The libraries differ in breadth and not in footprint, so size does not settle the question.
- **Fast moving.** `genai` published 0.7.6, 0.7.7 and 0.8.0-alpha.1 between 2026-11-28 and 2026-12-03. An adapter over a wire format is small and changes when the vendor changes the format. Adopting a library moves that work onto someone else's release schedule.
- **Audit needs the wire.** The audit record keeps what was sent and received ([provenance and audit](agent-runtime.md#provenance-and-audit)), and libraries that normalize every provider can hide part of it. This is a design consideration and is not measured.

The evidence leans toward thin adapters behind the provider trait, on one HTTP client, for the OpenAI-compatible and Anthropic interfaces, and the AWS SDK for Bedrock behind an optional feature, because request signing is not worth reimplementing. `genai` is the fallback if the schedule forces adoption, and it would stay behind the same trait. `rig-core` overlaps with the harness that Sysora builds, so it is a poor fit as a dependency. The ADR on provider adapters makes the decision.

### The Model Context Protocol

- **The official Rust SDK.** `rmcp`, in `modelcontextprotocol/rust-sdk`, is at 3.13.0 (2026-12-09). Its README states support for the stable 2026-07-28 revision of the specification and compatibility with 2025-11-25 and earlier, with stdio and streamable HTTP transports and OAuth support. crates.io lists Apache-2.0. The licence file describes a transition from MIT to Apache-2.0: new contributions are Apache-2.0, and contributions whose authors have not agreed to relicense stay MIT. Both are compatible with Apache-2.0, and both need their notices kept.
- **The 2026-07-28 revision.** Its changelog removes protocol-level sessions and the `Mcp-Session-Id` header, so the protocol is stateless, and removes `ping`, `logging/setLevel` and `notifications/roots/list_changed`. A client written for 2025-11-25 needs changes.
- **What the specification says about trust.** Clients must treat tool annotations as untrusted unless they come from trusted servers, and a server must check that an access token was issued for it as the audience (RFC 8707).

The public record of attacks on MCP clients and servers, each entry re-read at its source:

| Class | Record |
|---|---|
| A server poisons a tool description, or changes it after approval | Invariant Labs notification of 2025-04-01 |
| A trusted configuration changes after approval | CVE-2025-54136, Cursor: persistent code execution through a configuration file in a shared repository. CVSS 7.2 from the advisory, 8.8 in NVD |
| A malicious server attacks its client | CVE-2025-6514, `mcp-remote`: command injection from the authorization endpoint URL. CVSS 9.6 |
| A developer tool without authentication | CVE-2025-49596, MCP Inspector before 0.14.1: remote code execution because the client and the proxy did not authenticate. CVSS 9.4 (v4.0) |
| A reference server that leaves its directory | CVE-2025-53109, Filesystem server: access to unintended files through symlinks. CVSS 7.3 (v4.0) |
| Survey | [arXiv 2603.22489](https://arxiv.org/abs/2603.22489) (2026-03-23), threat modeling of prompt injection with tool poisoning |

The design inputs for a tool provider follow from that record. Hash the tool name, description, schema and annotations when a server is approved, and quarantine the server when any of them changes. Never approve automatically, and show the exact command of a stdio server. Treat annotations, descriptions and results as untrusted data. Run stdio servers in a sandbox, give each server its own credentials, and never forward a token to another service. Limit time and output size, and audit every call. The proposal is to use `rmcp` behind a Sysora trait that enforces these rules, and to expose no MCP server over HTTP unless a use case requires one.

### Coding-agent harnesses

| Harness | Licence, language | What the documentation describes | Taken |
|---|---|---|---|
| Codex CLI | Apache-2.0, Rust | Sandbox modes (read-only, workspace-write, danger-full-access) that are separate from the approval policy. On Linux a helper uses bubblewrap for filesystem and namespace isolation and seccomp for system calls, sets `no_new_privs`, and blocks `io_uring` and `AF_VSOCK`. Command rules are written in Starlark, decide allow, prompt or forbidden, and the most restrictive match wins | The sandbox kept apart from approvals, rules as data, the most restrictive match wins |
| mini-swe-agent | MIT, Python | `bash` is the only tool, each action is one subprocess call, and the history is a linear list of messages that is also the trajectory. The README claims more than 74% on SWE-bench Verified, a vendor figure | A minimal loop and a replayable transcript |
| OpenHands | MIT, Python and TypeScript | Persisted conversations and a context condenser that summarizes older turns | An event log and a condenser |
| Goose | Apache-2.0, Rust | Autonomous, manual and smart approval modes, and automatic compaction at 80% of the token limit or 225,000 tokens, whichever comes first | Rust components |
| Aider | Apache-2.0, Python | A repository map and a git commit for every change. Last push 2026-05-22 | The repository map and easy undo |
| Claude Code | Proprietary | Permission rules evaluated in the order deny, ask, allow, hooks that run around tool calls, and an optional sandbox for shell commands on Linux built on bubblewrap | Deny-first precedence |

OpenCode (MIT) and Cline (Apache-2.0), both in TypeScript, are active and were not studied beyond their licences and activity. Roo Code was archived on 2026-05-15 and is not a source of design.

Benchmarks need care:

- **SWE-bench Verified.** The leaderboard data lists 180 entries. The best is 79.2%, and the newest entry is dated 2026-02-26. OpenAI stopped evaluating it: an audit of a 27.6% subset of problems that models often failed to solve found at least 59.4% with flawed tests that reject correct solutions, and the set is, in its words, increasingly contaminated. A paper asks whether the benchmark measures agent ability or model memory ([arXiv 2512.10218](https://arxiv.org/abs/2512.10218)).
- **Small models.** Among the entries whose model names carry a size of 8B or less, the best is 23.2% (MCTS-Refine-7B, not verified by the maintainers). Entries built on Qwen3-Coder-30B-A3B-Instruct, a mixture-of-experts model with 30B parameters in total, score between 51.6% and 60.4%, and none of the three is verified by the maintainers. Searching names for sizes is a heuristic.
- **Fresh tasks.** SWE-rebench and SWE-bench-Live publish newer tasks and are less exposed to memorization. Their scores are not copied here because they change.

The plan therefore does not assume that a small local model can repair a repository end to end. The Coder's model is chosen by provider configuration, and a small local model is useful first for narrow steps such as locating code ([E13](research-plan.md#e13-code-localization-from-runtime-evidence)). E14 and E15 report results per model size and compare against a hosted model, and their acceptance criteria already say so.

### Isolating the code that the Coder runs

| Mechanism | Limits | Needs | Read on 2026-12-11 |
|---|---|---|---|
| Landlock | Filesystem access, and TCP from ABI 4. It does not filter system calls | An unprivileged process. The ABI version depends on the kernel, so the process detects what the running kernel offers. Landlock first arrived in Linux 5.13 | `landlock` crate 0.4.8 of 2026-11-20, MIT OR Apache-2.0 |
| seccomp | System calls | An unprivileged process that has set `no_new_privs` | `seccompiler` 0.5.0 of 2025-03-07, Apache-2.0 OR BSD-3-Clause |
| bubblewrap | Mount, PID, network and IPC namespaces | Unprivileged user namespaces | An LGPL-2.1 program that Sysora would run and not link. Its README says it is not a complete, ready-made sandbox. Advisory GHSA-pxhw-h44j-8pfx (CVE-2026-87766, CVSS 8.8, 2026-08-26): symlink traversal while the sandbox was being set up allowed writes outside it, fixed in 0.12.0. A second advisory of 2026-04-23 covers setuid mode |
| Unprivileged user namespaces on Ubuntu | Not a limit but a prerequisite of the rows above | Ubuntu 24.04 restricts them by default through AppArmor, so a profile is needed | Qualys reported three bypasses on 2025-03-27 and nine AppArmor vulnerabilities (CrackArmor) on 2026-03-12 |
| gVisor | A user-space kernel between the workload and the host kernel | `runsc` | A write-up of 2026-12-08 describes four chained flaws that let a hostile container image run code as host root. The project's release notes say which release fixed them |
| Firecracker, Cloud Hypervisor | Hardware-virtualized guests that do not share the host kernel | KVM | Both have published high-severity advisories: two for Firecracker and three for Cloud Hypervisor, all in 2026 |

Resource limits belong to cgroups v2, which can be delegated to an unprivileged service. Per-process `rlimit` values are not enough: `RLIMIT_NPROC` counts per real user and is not enforced for privileged processes, so `pids.max` is the control for process counts.

A proposal for tiers, to be decided in the ADR on sandbox backends:

| Tier | Work | Isolation |
|---|---|---|
| 0 | Read-only analysis | Landlock with read-only rules, seccomp, `no_new_privs`, limits from a service scope, no network and no privilege |
| 1 | Tests of an untrusted repository | bubblewrap or rootless Podman with user, PID and network namespaces, a read-only root, a writable workspace only, seccomp, cgroup limits and egress through an allowlist proxy. Where user namespaces are blocked, Landlock and seccomp, and the report says so |
| 2 | Hostile binaries | A microVM with a throwaway image and no host mounts. A container that relies on user namespaces alone is not enough |

Sysora detects the Landlock ABI and the availability of user namespaces at start-up, and refuses work that needs more isolation than it finds.

### Policy engines and defenses against injection

- **Policy languages.** `cedar-policy` 4.15.0 (Apache-2.0) denies by default, and a forbid policy overrides any permit (its documentation). The paper of its authors ([arXiv 2403.04651](https://arxiv.org/abs/2403.04651), 2024-03-07) describes a language designed to be ergonomic, fast, safe and analyzable, and reports benchmarks that are vendor measurements of an older version. OPA is written in Go, and `regorus` 0.15.0 from Microsoft is a Rust evaluator for its language. `starlark` 0.14.3 (Apache-2.0) is the language of the Codex command rules, and `cel` 0.16.1 (MIT) implements the Common Expression Language. Typed Rust enums need no dependency, and the decision inputs of the executor are few: the tool, the path, the network and the labels of the data involved.
- **Defenses against injection.**

| Idea | Source | Use in Sysora |
|---|---|---|
| Never combine private data, untrusted content and a way to communicate externally | Willison, "The lethal trifecta" (2025-06-16) | A deterministic gate that refuses or asks when a session would hold all three |
| At most two of: untrusted input, access to sensitive systems or private data, and the ability to change state or communicate externally | Meta, "Agents Rule of Two" (2025) | The same gate. It needs provenance labels on context items |
| Design patterns that keep untrusted input from triggering consequential actions, such as plan then execute | Beurer-Kellner et al., [arXiv 2506.08837](https://arxiv.org/abs/2506.08837) (2025-06-10) | Plan then execute for investigations: the plan is fixed before untrusted evidence is read |
| Track data flow and enforce policy at tool calls | CaMeL, [arXiv 2503.18813](https://arxiv.org/abs/2503.18813): 77% of AgentDojo tasks solved with provable security, against 84% for an undefended system | A design input: labels and policy at the call site. The full design, in which a model writes a program that an interpreter runs, is a research system |
| Detect injected text | OWASP LLM01:2025: it is unclear whether fool-proof methods of prevention exist | Telemetry only, never a gate |
| Limit functionality, permissions and autonomy | OWASP LLM06:2025, Excessive Agency | Typed tools and grants, as in the [tool engine](agent-runtime.md#tool-engine) |

The evidence leans toward typed Rust rules first, with command-prefix rules in a data file in the style of Codex, and an existing language such as Cedar only if operators have to write and analyze policies themselves. It also leans toward provenance labels, a gate for the trifecta and the Rule of Two, and plan then execute for investigations. CaMeL informs the design and is not a dependency. The ADR on the policy language makes the decision.

### What this section takes, avoids and leaves unverified

- **Taken.** A sandbox kept apart from approvals, rules as data in which the most restrictive match wins, a replayable transcript as the trajectory, a condenser and an event log, deny-first precedence, and provenance labels with a deterministic gate.
- **Avoided.** A model-rated risk score or an injection detector as the only gate, a tool server that is on by default, approval prompts as the only control, an agent framework as a dependency of the harness, and reimplemented request signing.
- **Not verified.** Whether any provider clause applies to Sysora. The behavior of the libraries, which was read from READMEs and manifests and not run. Scores on Multi-SWE-bench, SWE-rebench and SWE-bench-Live. Kernel-side Landlock vulnerabilities. Per-file licences of Cloud Hypervisor. Rootless operation of Firecracker and Cloud Hypervisor. The numbering of the OWASP 2026 list.
