# Modules and boundaries

> The crates under [What exists](#what-exists) are in the workspace. The [target map](#the-target-map) after them keeps the rows of the crates that are still proposals, and a row of a crate that exists describes its role. A proposed crate is created when its milestone starts, not before. The rules are meant to be enforced by a test, and the test is described under [Enforcement](#enforcement) and does not exist yet.

The [autonomy architecture](autonomy.md) and the [agent runtime](agent-runtime.md) add a lot of capability to a system whose agent measures about 6 MiB resident and 3.5 MB on disk. The way to keep that is to decide, before the code exists, which crates may know about which, and to make the build fail when the answer is wrong.

## Principles

1. **A crate exists for a boundary.** A boundary is a dependency that must not exist, a binary that must stay small, or a privilege that must stay separate. A module that is only a tidy way to split code stays a module.
2. **Dependencies point down.** A crate depends on crates of its own layer or of a lower one. A lower crate never knows what is above it.
3. **The host binary is a budget.** What links into the per-host agent is decided by a rule and checked, because every dependency there is paid for on every monitored machine.
4. **Authority is a crate boundary.** The code that can execute actions on a system has a closed dependency list and no model code in it.
5. **Python is outside.** Python and Rust meet only through files with a versioned format, never through a library call in the runtime.
6. **No `unsafe` in Sysora's own code.** The workspace forbids it today and keeps forbidding it. Operating system facilities that need it, such as eBPF loading, sandboxing and system calls, come through audited crates that are admitted one by one by an ADR.

## What exists

Every crate below is in the workspace. The dependencies are the Sysora crates in the `[dependencies]` of the crate, found with `cargo metadata`, and a name in parentheses is an optional dependency that a feature of the crate turns on. The line counts are `wc -l` over every `.rs` file in the directory of the crate, tests included, measured on 2026-12-22, except `sysora-collectors` and `sysora-dbus`, measured on 2026-12-23.

### Host plane

| Crate | Role | Depends on (Sysora) | Rust lines |
|---|---|---|---|
| `sysora-telemetry` | Timestamp, metric, label and sample types shared by every Sysora component. | none | 1,399 |
| `sysora-host` | Resolves /proc, /sys and the host root so Sysora can observe a host from a container. | none | 127 |
| `sysora-event-engine` | Bounded in-memory time series, windows and trend statistics for Sysora. | telemetry | 3,641 |
| `sysora-collectors` | Collectors that read Linux kernel interfaces and produce Sysora telemetry samples. | graph, host, telemetry, (dbus), (redact) | 30,244 |
| `sysora-dbus` | A minimal read-only D-Bus client for the system bus: the subset of the wire protocol that the `systemd-units` collector needs. | none | 3,767 |
| `sysora-cloud` | Offline detection of the cloud, orchestrator and container a Sysora agent runs in. | host, telemetry | 1,513 |
| `sysora-observers` | Observers that turn metric streams into findings and incidents: statistical detectors and small models. | event-engine, models, telemetry | 14,262 |
| `sysora-models` | Model packs, integrity checks and CPU inference for the small Sysora models. | none | 4,755 |
| `sysora-graph` | A bounded temporal graph of what runs on a host: entities with stable identity, observed relations kept apart from inferred ones. | telemetry | 5,565 |
| `sysora-probes` | Typed, read-only probes of a Linux host with a cost class, a risk class, a time budget and a bound on their output. | graph, host, telemetry | 2,021 |
| `sysora-cognition` | Bounded investigation of a host fault: a blackboard of hypotheses, information-gain selection of read-only probes, budgets and a versioned case file. | graph, probes, telemetry | 1,788 |
| `sysora-agent` | The Sysora agent: collects, observes, correlates and reports, as a library you can embed or run. | cloud, cognition, collectors, event-engine, graph, host, models, observers, probes, redact, telemetry, trust | 15,655 |
| `sysora-redact` | Secret redaction, log fingerprinting, adaptive sampling and egress policy for data that leaves the agent. | telemetry | 6,381 |
| `sysora-trust` | Ed25519 trust roots and detached signature verification for Sysora packs. | none | 673 |
| `sysora-registry` | Pinned, size-bounded and signature-checked retrieval of model packs. | models, trust | 2,039 |
| `sysora-schema` | The JSON Schema of the Sysora configuration file, generated from the Rust types. | (agent) | 47 |
| `sysora-prompt` | Interactive terminal prompts with colors and animation, testable without a terminal. | none | 3,965 |
| `sysora-cli` | The sysora command line: run the agent, inspect a host and check an installation. | agent, cloud, collectors, event-engine, host, models, observers, prompt, redact, registry, schema, telemetry, trust, (audit), (code), (console), (evidence), (executor), (harness), (hub), (intelligence), (mcp), (policy), (protocol), (provider), (sandbox), (sdk), (secret), (tool), (transport), (uplink) | 27,340 |

### Hub

| Crate | Role | Depends on (Sysora) | Rust lines |
|---|---|---|---|
| `sysora-protocol` | The wire protocol between Sysora agents and the Hub: messages, a bounded codec and version negotiation. | none | 3,203 |
| `sysora-transport` | TLS 1.3 mutual authentication, framed message streams and credential handling for the Sysora Hub link. | protocol | 3,015 |
| `sysora-spool` | A bounded, restart-safe on-disk queue that keeps agent records until the Hub acknowledges them. | none | 1,373 |
| `sysora-uplink` | The agent side of the Hub link: a non-blocking sink with a bounded spool, redaction, store-and-forward, the status and case file producers and its own series. | agent, cognition, observers, protocol, redact, spool, telemetry, transport | 3,775 |
| `sysora-hub` | The Sysora Hub: receives records from many hosts over mutual TLS, stores incidents per tenant, serves a read API, paged and with a change feed of incidents, on a Unix socket and to operators over mutual TLS, and announces and exports through optional features. | protocol, telemetry, transport, (notify), (otel) | 6,988 |
| `sysora-sdk` | A typed, bounded and read-only client of the Hub read API over the Unix socket or the operator listener: paging, a polled change feed, typed errors, no call that writes. The agent does not link it. The Node counterpart is `packages/sdk`. | protocol, transport | 2,870 |
| `sysora-console` | The read-only web view of one tenant behind `sysora hub console`: server-rendered pages, every host text escaped, a strict Content-Security-Policy, bounded connections, loopback or Unix socket only. | protocol, sdk | 4,835 |
| `sysora-notify` | Notification channels of the Hub: webhook, Slack, Teams and PagerDuty, with destination allowlists, deduplication, retries and rate limits. Linked only by a Hub built with the `notify` feature. | provider, provider-http, redact, secret, telemetry | 2,885 |
| `sysora-otel` | OTLP over HTTP with JSON export of findings, incidents and the status of hosts, with a bounded queue and retries. Linked only by a Hub built with the `otel` feature. | provider, provider-http, redact, secret, telemetry | 1,681 |

### Intelligence and execution planes

| Crate | Role | Depends on (Sysora) | Rust lines |
|---|---|---|---|
| `sysora-secret` | Credential references, secret values that cannot be printed or serialized, and redaction. | none | 1,478 |
| `sysora-provider` | Provider-independent model layer: messages, capabilities, the egress gate, budgets, retries, fallbacks and an audit record. | secret, telemetry | 4,506 |
| `sysora-provider-http` | One small blocking HTTP client for the provider adapters: rustls, strict timeouts, bounded bodies, no redirects, secrets only in headers. | provider, secret | 1,414 |
| `sysora-provider-openai` | Provider adapter for OpenAI-compatible chat completion endpoints: OpenAI, vLLM, LM Studio and the llama.cpp server. | provider, provider-http, secret | 1,381 |
| `sysora-provider-ollama` | Provider adapter for the native Ollama API: chat, tool calls, streaming, model listing and capability discovery. | provider, provider-http, secret | 1,267 |
| `sysora-provider-anthropic` | Provider adapter for the Anthropic Messages API: chat, tool use, streaming and model lookup. | provider, provider-http, secret | 1,477 |
| `sysora-provider-bedrock` | Provider adapter for Amazon Bedrock through the Converse API, with request signing implemented in the crate. | provider, provider-http, secret | 1,652 |
| `sysora-provider-gguf` | Provider adapter that runs a local GGUF model through a supervised llama-server child process on loopback. | provider, provider-openai, secret | 1,847 |
| `sysora-provider-contract` | Test support for provider adapters: a hermetic mock server, recorded transcripts and the contract suite every adapter runs. | provider, secret, telemetry | 1,478 |
| `sysora-intelligence` | The providers file of the intelligence plane: strict TOML schema, validation, editing, and the factory that builds a gateway from it. | provider, provider-anthropic, provider-bedrock, provider-gguf, provider-ollama, provider-openai, secret | 1,218 |
| `sysora-audit` | A tamper-evident audit trail: a hash-chained, keyed log in verifiable segments. | telemetry | 5,180 |
| `sysora-tool` | Typed tools for agents: schemas, risk classes, grants, argument provenance and a registry that refuses what does not match. | audit, telemetry | 3,569 |
| `sysora-policy` | Operator policy for agents: a strict file the agent cannot write and a pure decision function over typed tool calls. | audit, telemetry, tool | 6,653 |
| `sysora-evidence` | Read-only evidence tools for agents: series from a trace, the status file and the open incidents. | agent, observers, telemetry, tool | 910 |
| `sysora-harness` | A persistent, budgeted, policy-gated tool-calling loop for language models, with no provider dependency. | audit, policy, telemetry, tool | 3,876 |
| `sysora-reasoner` | The Reasoner role: a bounded context from a case file, a harness session with read-only local probes, a diagnosis whose claims are checked in code or an escalation record, the adapter from the provider layer to the harness, the scoring of diagnoses on recorded Lab runs and the export of a session as a training trajectory. Linked only behind the `reasoner` feature of the command line. | audit, cognition, graph, harness, host, policy, probes, provider, redact, telemetry, tool | 9,426 |
| `sysora-executor` | Typed, policy-gated remediation actions with dry run, verification and rollback. | audit, policy, telemetry, tool | 2,918 |
| `sysora-code` | Read-only repository access, search, discovery and confined patches for Sysora, with no code execution. | none | 12,574 |
| `sysora-sandbox` | Confined execution of untrusted commands for Sysora with honest isolation tiers. | none | 3,286 |
| `sysora-mcp` | Model Context Protocol client with pinned descriptions and a read-only server for Sysora. | code, sandbox | 3,903 |
| `sysora-coder` | The Coder: locates code from runtime facts, proposes a patch in a private copy through typed tools and verifies it with the tests of the repository. | audit, code, cognition, harness, policy, provider, redact, sandbox, secret, telemetry, tool | 13,819 |

### Tooling

| Crate | Role | Depends on (Sysora) | Rust lines |
|---|---|---|---|
| `sysora-lab` | The Sysora Lab and Bench: fault injection on disposable hosts, labeled runs, overhead and portability measurements. | collectors, host, telemetry | 7,761 |
| `sysora-fixtures` | Test support: fake /proc and /sys trees, seeded randomness and small statistics for the host-model experiments. | host | 1,328 |

The workspace has 50 crates and 248,728 lines of Rust. `sysora-prompt` depends on no Sysora crate, and only `sysora-cli` depends on it.

The default `sysora` binary links 74 external crates, counted with `cargo tree -p sysora-cli -e normal` on 2026-12-22: `clap`, `rustix`, `safetensors`, `serde`, `toml`, `tracing`, the hashes and the signature crate of the pack checks, and what they need. It has no async runtime and no TLS or HTTP stack. Each feature that adds a stack is off by default and adds crates: `hub` and `mcp` bring the count to about 95 and 97, and `intelligence` to about 95. `notify` and `otel` each add 11 external crates to `hub`, 106 in all, because they use the HTTP client of the providers. That is why the agent is small, and it is the property that the [packaging rules](#packaging) protect.

## The target map

A crate that is listed under [What exists](#what-exists) is built, whatever its row says about the milestone that created it. The crates that do not exist yet are `sysora-features`, whose specification lives in [features](features.md) and is implemented in `sysora-models` and `ml/`, and `sysora-coder`. "Needs" names the milestone of the [roadmap](roadmap.md) that creates the crate.

### Shared

| Crate | Role | Needs |
|---|---|---|
| `sysora-telemetry` (grows) | Adds the schema-versioned record types of the [data contracts](autonomy.md#data-contracts), the data quality and capability vocabulary of [ADR 0011](adr/0011-explicit-data-quality-and-capability-registry.md), and evidence identifiers | M0 |
| `sysora-protocol` | The wire types between the host agent and the Hub. Types and codec only, no transport | M10 |
| `sysora-tool` | The tool trait, declarations, schemas, risk classes, capability grants and handles. No async runtime, no network, no model | M9 |
| `sysora-audit` | The hash-chained audit record, checkpoints and verification | I1 |
| `sysora-secret` | Credential references, the secret types that do not print, and the loaders. The only crate that holds secret bytes | I0 |

### Host plane

| Crate | Role | Needs |
|---|---|---|
| `sysora-collectors`, `sysora-cloud` (grow) | More sources, event sources, read deadlines, the capability registry | M0 to M5 |
| `sysora-event-engine` (grows) | Multi-resolution tiers, quotas per owner, window results that carry their state | M0, M1 |
| `sysora-graph` | The entity table, identity and the bounded temporal graph, with observed and inferred edges apart. Built under this name instead of `sysora-entities`, see [ADR 0028](adr/0028-entity-graph-and-attribution.md) | M2, M6 |
| `sysora-features` (proposal) | The feature extraction specification and its Rust implementation, tested against vectors produced by Python | M7 |
| `sysora-models` (grows) | More architectures, and the inference runtime chosen by an ADR | M7 |
| `sysora-observers` (grows) | The same contract. Evaluators handle every data state | M0 |
| `sysora-probes` | The typed read-only probes of the host, with their cost and risk classes and budgets. See [ADR 0029](adr/0029-typed-read-only-probes-on-a-recording-filesystem-handle.md) | M9 |
| `sysora-cognition` | The blackboard, the hypotheses, the policy trait and the case file. The host agents are minimal, see [investigation](investigation.md) | M9 |
| `sysora-agent` (grows) | The governor, independent schedules, bounded queues, the sinks | M1 |
| `sysora-cli` | The `sysora` binary. `init` exists for the settings of today. With the `intelligence` feature it has the provider and agent configuration commands, and `init` offers to add a provider. See [packaging](#packaging) | I0 |

### Intelligence plane

| Crate | Role | Needs |
|---|---|---|
| `sysora-provider` | The provider trait and the neutral request, message, event and error types. No vendor code | I0 |
| `sysora-provider-openai`, `-ollama`, `-anthropic`, `-bedrock`, `-gguf` | One adapter per crate, each behind a feature of the composition root | I0, I3 |
| `sysora-secret` | Credential references (`env:`, `file:`, `credential:`) and secret values that do not print and are zeroed. With the adapters that send a key, it is the only crate that reads secret bytes, and a test lists them | I0 |
| `sysora-provider-http` | The blocking HTTP client with rustls that the HTTP adapters share: bounded bodies and times, no redirects, no proxy | I0 |
| `sysora-provider-contract` | The mock server and the contract tests that every adapter passes. A dev-dependency | I0 |
| `sysora-intelligence` | The `providers.toml` schema and validation, the factory that builds a gateway from it and the provider test runner. Linked only by the `intelligence` feature of the CLI | I0 |
| `sysora-harness` | Sessions, the loop, context building and compression, budgets, approvals, the session store | I1 |
| `sysora-policy` | The typed policy engine. Inputs are typed requests and outputs are decisions. It cannot link a provider crate | I2 |
| `sysora-code` | Repository access, search, syntax queries, symbols, patches. No model. Built ([ADR 0046](adr/0046-code-intelligence-without-a-git-library.md)) | I4 |
| `sysora-sandbox` | Sandbox backends, workspaces, resource limits and the escape test fixtures. Built for the process and namespace tiers ([ADR 0047](adr/0047-tiered-sandbox-without-unsafe-code.md), [sandbox.md](sandbox.md)) | I5 |
| `sysora-coder` | The Coder role: locating code, the patch loop, regression detection, diff review | I6 |
| `sysora-mcp` | MCP client and server. Built, without TLS ([ADR 0048](adr/0048-mcp-client-and-read-only-server.md)) | I4, I7 |
| `sysora-hub` | Ingest, storage, fleet, case files, the API for the Console and the CLI | M10 |

### Execution plane

| Crate | Role | Needs |
|---|---|---|
| `sysora-executor` | The closed catalog of actions, signature and precondition checks, dry run, verification and rollback. No shell | I9 |

### Outside the runtime

| Path | Role |
|---|---|
| `ml/` | Python for datasets, training and evaluation. It reads and writes the formats listed under [the boundary with Python](#the-boundary-with-python) |
| `lab/` | The fault injection and workload harness. Rust and shell, run only on machines that are made for it ([research plan](research-plan.md#environments)). Its first scripts are in `scripts/` today |
| `tools/` | Build and check programs, such as the dependency check. They are not part of any release binary |

## Layers and rules

```mermaid
flowchart TB
  subgraph L4["Layer 4: binaries and composition roots"]
    CLI["sysora-cli"]
    AGT["sysora-agent"]
    HUB["sysora-hub"]
    EXE["sysora-executor"]
  end
  subgraph L3["Layer 3: cognition and orchestration"]
    COG["cognition"]
    HAR["harness"]
    COD["coder"]
    MCP["mcp"]
    PRB["probes"]
  end
  subgraph L2["Layer 2: sensing, evaluation and capability"]
    COL["collectors, cloud"]
    OBS["observers"]
    ENT["entities"]
    COD2["code"]
    SBX["sandbox"]
    POL["policy"]
    PRV["provider and adapters"]
  end
  subgraph L1["Layer 1: engines"]
    EVE["event-engine"]
    MOD["models, features"]
    TOOL["tool"]
    AUD["audit"]
  end
  subgraph L0["Layer 0: types"]
    TEL["telemetry"]
    HST["host"]
    PRO["protocol"]
    SEC["secret"]
  end
  L4 --> L3 --> L2 --> L1 --> L0
```

A crate may depend on crates in its own layer or below. Within the diagram, the specific rules that matter more than the layering are these:

| Rule | Statement | Why |
|---|---|---|
| R1 | The host agent's dependency closure contains no provider, harness, coder, sandbox, MCP, Hub or HTTP client crate | Keeps the monitored host small and without the network surface of a model client |
| R2 | The host plane and the intelligence plane meet only through `sysora-protocol` and `sysora-tool` | One narrow, typed seam that can be reviewed and fuzzed |
| R3 | `sysora-executor` depends on an allowlist of crates, and none of them is a model, provider, harness, MCP or Coder crate | Model code cannot reach the code that holds authority |
| R4 | `sysora-policy` depends on no provider crate and parses no model text | The decision is independent of the thing it judges ([ADR 0014](adr/0014-reasoning-separate-from-execution.md)) |
| R5 | Provider adapters are leaves. Nothing depends on an adapter except a composition root, behind a feature | A new vendor is a new crate and no other change |
| R6 | Only `sysora-secret` reads secret bytes. Other crates hold references and typed secrets that cannot be formatted or serialized | A leak needs a code change in one reviewed crate |
| R7 | No Python in a release artifact. The lock file contains no binding to an interpreter, and no image installs one | Python stays in research |
| R8 | `unsafe` is forbidden in Sysora crates. A dependency that needs it is admitted by an ADR and listed in `deny.toml` | Memory safety of our own code is checked by the compiler |
| R9 | Heavy dependencies sit behind features that are off in the host build: TLS stacks beyond the Hub client, async runtimes, parsers for source code, inference engines | A small default |
| R10 | Tools are the only way an agent acts, and they receive capability handles for what they were granted, never the process environment | [ADR 0012](adr/0012-agents-separate-from-sensing.md), SR-1 and SR-22 in the [threat model](threat-model.md#security-requirements) |

## Boundary contracts

What crosses each boundary, and in what type. Each row is a contract that gets a golden file and, for the first four, a fuzz target.

| Boundary | Carries | Format | Versioning |
|---|---|---|---|
| Host agent to Hub | Records: samples in summary, findings, incident events, capability reports, evidence | `sysora-protocol` messages | Explicit schema version and boot identifier in every record, with a documented compatibility window |
| Hub to host agent | Probe requests and budgets | `sysora-protocol` messages, validated again on the host | Same |
| Harness to tool | A typed call and a grant | `sysora-tool` types | The tool catalog hash is recorded in every session |
| Harness to provider | The neutral request, message and event types | `sysora-provider` types | Adapters map to and from the vendor format |
| Harness to policy | A typed request: who, what capability, which scope, what context | `sysora-policy` types | Policy files are versioned and hashed into the audit record |
| Policy to executor | A signed action: catalog entry, arguments, preconditions, expiry, nonce | Signed envelope | The catalog is versioned and closed |
| Anything to audit | An entry that carries the hash of the previous one | `sysora-audit` entries | Chain checkpoints are signed |
| Sandbox to anything | A result: exit status, output, artifacts, resource use | `sysora-sandbox` types | None beyond the crate version |
| Python to Rust | Model packs, feature vectors, calibration files | Files, below | A format version in each file |
| Rust to Python | Recorded series, trajectories, evaluation results | Files, below | A format version in each file |

## The boundary with Python

The runtime does not import Python and Python does not import the runtime. The two sides share specifications and files.

| Artifact | Producer | Consumer | Guarantee |
|---|---|---|---|
| Feature specification | A document under `docs/` and a machine-readable file | Both | A Rust implementation and a Python one pass the same golden vectors, so a feature means the same thing in training and in production |
| Model pack | `ml/` export | `sysora-models` | The integrity and memory-budget checks that exist today |
| Recorded series | The agent's recorder sink | `ml/` | Versioned, with the capability state of each series so that missing data is never read as zero |
| Trajectories | The harness export, after redaction | `ml/` | Outcomes are attached and verified, and the generating model and its terms are recorded |
| Evaluation reports | `ml/` | The release process | A report states the split, the baselines and the intervals |

## Packaging

The host agent and the central side have different needs, so they are different artifacts even if one command line front end serves both.

| Artifact | Contains | Target |
|---|---|---|
| `sysora` (host) | The v0.1 crates, the entities, features and cognition crates, the Hub client and the typed probes | Stays small. 3.5 MB today. **Target, to validate:** at most 10 MB stripped on the supported architectures, and resident memory within the [budget](budgets.md#the-envelope) |
| `sysora-hub` | The Hub, the harness, providers, tools, code intelligence, MCP and the Console | Reported, not capped. Runs on a server or workstation |
| `sysora-executor` | The executor and its dependencies | As small as its action catalog allows |

Whether the first two share one command line with features or ship as separate programs is an open question in [agent runtime](agent-runtime.md#open-questions). Either way the host build must pass rule R1.

## Enforcement

The rules above are properties of the build, so a test checks them, and a review checklist covers what the test cannot.

- **The dependency test.** A program under `tools/` reads the workspace graph with `cargo metadata`, assigns each crate to a layer and a plane from a checked-in table, and fails on any edge that breaks a rule. It computes the dependency closure of each binary and compares it with an allowlist, for R1 and R3. CI runs it on every pull request.
- **`cargo deny`.** The existing configuration bans by licence and source. It gains bans on interpreter bindings (R7) and a list of crates that may appear only behind a named feature (R9).
- **The `unsafe` lint.** The workspace lint stays at `forbid` (R8).
- **Size and closure budgets.** CI records the stripped size of each binary and the number of crates in its closure, and fails when the host agent passes its budget without an ADR that raises it.
- **Review checklist for a new crate or dependency.** Which boundary justifies it, which layer and plane, what it adds to which binary, its licence, its maintenance, whether it needs `unsafe`, and which test enforces its rules.
- **Review checklist for a new provider.** An adapter crate, the contract tests that every adapter passes, the error mapping, the capability table entry and no change anywhere else. If a change elsewhere is needed, the abstraction is wrong and the abstraction is what gets fixed.

## Adding a capability: where does it go?

| If it | It goes in |
|---|---|
| Reads a kernel interface | `sysora-collectors`, with a capability entry and a cost class |
| Judges a window of series | `sysora-observers` |
| Chooses what to look at next | `sysora-cognition`, through `sysora-probes` |
| Calls a model | `sysora-harness` through `sysora-provider` |
| Reads or changes source code | `sysora-code`, run through `sysora-sandbox` when it executes anything |
| Changes a system | `sysora-executor`, with a catalog entry, a policy and a test |
| Decides who may do any of the above | `sysora-policy` |
