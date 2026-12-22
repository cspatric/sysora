# Modules and boundaries

> The crates in the first table exist. Everything after it is a proposal, and a crate in it is created when its milestone starts, not before. The rules are meant to be enforced by a test, and the test is described under [Enforcement](#enforcement) and does not exist yet.

The [autonomy architecture](autonomy.md) and the [agent runtime](agent-runtime.md) add a lot of capability to a system whose agent measures about 6 MiB resident and 3.5 MB on disk. The way to keep that is to decide, before the code exists, which crates may know about which, and to make the build fail when the answer is wrong.

## Principles

1. **A crate exists for a boundary.** A boundary is a dependency that must not exist, a binary that must stay small, or a privilege that must stay separate. A module that is only a tidy way to split code stays a module.
2. **Dependencies point down.** A crate depends on crates of its own layer or of a lower one. A lower crate never knows what is above it.
3. **The host binary is a budget.** What links into the per-host agent is decided by a rule and checked, because every dependency there is paid for on every monitored machine.
4. **Authority is a crate boundary.** The code that can execute actions on a system has a closed dependency list and no model code in it.
5. **Python is outside.** Python and Rust meet only through files with a versioned format, never through a library call in the runtime.
6. **No `unsafe` in Sysora's own code.** The workspace forbids it today and keeps forbidding it. Operating system facilities that need it, such as eBPF loading, sandboxing and system calls, come through audited crates that are admitted one by one by an ADR.

## What exists

| Crate | Role | Depends on (Sysora) | Rust lines, tests included |
|---|---|---|---|
| `sysora-telemetry` | Metric, label, sample, series key, timestamp, unit and duration types | none | 1,399 |
| `sysora-host` | The paths of the observed host, so that a pod can observe its node | none | 126 |
| `sysora-models` | Model pack format, manifest, integrity, memory budget, dense network forward pass | none | 1,733 |
| `sysora-event-engine` | Series store, ring buffers and windows | telemetry | 1,111 |
| `sysora-collectors` | The 13 collectors, rate tracking and the collector set with health and backoff | host, telemetry | 9,335 |
| `sysora-cloud` | Offline detection of provider, orchestrator, container runtime and virtualization | host, telemetry | 1,513 |
| `sysora-observers` | Threshold, forecast, anomaly and shift evaluators, the model observer, hysteresis, findings and incidents | event-engine, models, telemetry | 5,315 |
| `sysora-agent` | The composition root: configuration, tick loop, sinks, status file, shutdown | cloud, collectors, event-engine, host, models, observers, redact, telemetry, trust | 5,165 |
| `sysora-redact` | Secret redaction, log fingerprints, adaptive sampling and the egress policy | telemetry | 6,373 |
| `sysora-trust` | Ed25519 keys, a keyring, detached signatures of the model manifest and the `[trust]` table | none | 621 |
| `sysora-registry` | Pinned, size-bounded pulls of model packs from a directory, an archive or HTTP, with the signature policy and a cache | models, trust | 2,039 |
| `sysora-schema` | The JSON Schema of the configuration file, generated from the types and committed | agent (only with `generate`) | 47 |
| `sysora-prompt` | Terminal prompts, a spinner and a virtual screen for tests | none | 3,704 |
| `sysora-cli` | The `sysora` binary: `init`, `agent`, `stop`, `run`, `snapshot`, `status`, `incidents`, `diagnose`, `health`, `doctor`, `config` with `check`, `show` and `schema`, `models` with `list`, `verify`, `install` and `pull`, `redact`, `replay`, `trace`, `completions`, `version`, `hub` (with the `uplink` and `hub` features), and the welcome menu | agent, cloud, collectors, event-engine, host, models, observers, prompt, redact, registry, schema, telemetry, trust, and optionally hub, protocol, transport and uplink | 10,936 |

The M10 crates below also exist. They are built behind the `uplink` and `hub` features of `sysora-cli`, and `sysora-agent` and the host closure do not depend on any of them.

| Crate | Role | Depends on (Sysora) |
|---|---|---|
| `sysora-protocol` | The wire frames, the bounded codec and the limits, no transport | none |
| `sysora-transport` | Mutual TLS 1.3 over rustls, enrollment, identities, pinning, in-memory and fault-injection links for tests | protocol |
| `sysora-spool` | The bounded, restart-safe on-disk queue | none |
| `sysora-uplink` | The agent side: the Hub sink, redaction, the worker, the `agent.hub.*` series | agent, observers, protocol, spool, telemetry, transport |
| `sysora-hub` | The Hub server, the SQLite store and the read API | protocol, telemetry, transport |

The line counts are `wc -l` over every `.rs` file in the directory of the crate, measured on 2026-12-14, except `sysora-redact`, `sysora-trust` and `sysora-registry`, measured on 2026-12-18. `sysora-prompt` depends on no Sysora crate, and only `sysora-cli` depends on it. It is a leaf of the host binary, and it adds no external package: it uses `rustix` and `thiserror`, which the workspace already had. The figures of about 6 MiB resident and 3.5 MB on disk in this document were measured before `sysora-prompt` and the commands `agent`, `stop`, `incidents`, `diagnose` and `models install` existed, and they have not been measured again. **Verify.**

| `sysora-cli` | The `sysora` binary: `init`, `agent`, `stop`, `run`, `snapshot`, `status`, `incidents`, `diagnose`, `health`, `doctor`, `config`, `models` with `list`, `verify` and `install`, `replay`, `trace`, `completions`, `version`, and the welcome menu. With the `harness` feature, which is off by default: `audit`, `policy`, `action` and `session` | agent, cloud, collectors, event-engine, host, models, observers, prompt, telemetry. With the `harness` feature also audit, evidence, executor, harness, policy, tool | 10,936 before the feature |
| `sysora-audit` | The keyed hash-chained audit log: writer, verifier, reader, recovery | telemetry | 5,180 |
| `sysora-tool` | Typed tools, risk classes, grants, argument provenance, approvals and the registry that enforces them | audit, telemetry | 3,569 |
| `sysora-policy` | The operator policy file, the pure decision function, the reloading engine and the simulator | audit, telemetry, tool | 6,653 |
| `sysora-evidence` | Read-only evidence tools over the status file and the recorded trace | agent, observers, telemetry, tool | 897 |
| `sysora-harness` | Persistent sessions, the tool-calling loop, budgets, approvals, the verifier and the model trait. No provider | audit, policy, telemetry, tool | 3,356 |
| `sysora-executor` | Four remediation actions with dry run, verification and rollback, behind an Authority. Closed dependency closure | audit, policy, telemetry, tool | 2,917 |
| `sysora-lab` | The Lab and Bench runner and the `sysora-lab` binary: the benchmark definition, the guard, the fault catalog, the campaigns, the overhead runner, the system call audit and the snapshot capture. It is a tool of the repository, and no host crate depends on it | collectors, host, telemetry | 7,761 |

The line counts are `wc -l` over every `.rs` file in the directory of the crate, measured on 2026-12-14, except those of the six rows added for the harness work, which were measured on 2026-12-18, and of `sysora-lab`, measured on 2026-12-19. `sysora-prompt` depends on no Sysora crate, and only `sysora-cli` depends on it. It is a leaf of the host binary, and it adds no external package: it uses `rustix` and `thiserror`, which the workspace already had. The figures of about 6 MiB resident and 3.5 MB on disk in this document were measured before `sysora-prompt` and the commands `agent`, `stop`, `incidents`, `diagnose` and `models install` existed, and they have not been measured again. The release build of `sysora` measured on 2026-12-18 is 4,506,728 bytes without the `harness` feature and 6,648,792 bytes with it, both stripped by the release profile, which the first number shows is not the 3.5 MB above. **Verify.**

External dependencies are few: `clap`, `clap_complete`, `rustix`, `safetensors`, `serde`, `serde_json`, `sha2`, `signal-hook`, `thiserror`, `toml`, `tracing` and `tracing-subscriber`, all declared once in the workspace. There is no async runtime and no HTTP or TLS stack. That is why the agent is small, and it is the property that the rules below defend.

## The target map

Crates marked **new** are proposals. "Needs" names the milestone of the [roadmap](roadmap.md) that creates the crate.

### Shared

| Crate | Role | Needs |
|---|---|---|
| `sysora-telemetry` (grows) | Adds the schema-versioned record types of the [data contracts](autonomy.md#data-contracts), the data quality and capability vocabulary of [ADR 0011](adr/0011-explicit-data-quality-and-capability-registry.md), and evidence identifiers | M0 |
| `sysora-protocol` **new** | The wire types between the host agent and the Hub. Types and codec only, no transport | M10 |
| `sysora-tool` **new** | The tool trait, declarations, schemas, risk classes, capability grants and handles. No async runtime, no network, no model | M9 |
| `sysora-audit` **new** | The hash-chained audit record, checkpoints and verification | I1 |
| `sysora-secret` **new** | Credential references, the secret types that do not print, and the loaders. The only crate that holds secret bytes | I0 |

### Host plane

| Crate | Role | Needs |
|---|---|---|
| `sysora-collectors`, `sysora-cloud` (grow) | More sources, event sources, read deadlines, the capability registry | M0 to M5 |
| `sysora-event-engine` (grows) | Multi-resolution tiers, quotas per owner, window results that carry their state | M0, M1 |
| `sysora-graph` | The entity table, identity and the bounded temporal graph, with observed and inferred edges apart. Built under this name instead of `sysora-entities`, see [ADR 0028](adr/0028-entity-graph-and-attribution.md) | M2, M6 |
| `sysora-features` **new** | The feature extraction specification and its Rust implementation, tested against vectors produced by Python | M7 |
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
| `sysora-console` | The web interface served by the Hub | after M10 |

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
