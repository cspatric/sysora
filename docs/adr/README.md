# Architecture Decision Records

An ADR captures one significant decision: the context, the choice, and its consequences. ADRs are how Sysora records hypotheses, limitations and decisions instead of leaving them implicit.

## Conventions

- File name: `NNNN-short-title.md`, numbered sequentially, never renumbered.
- Use [template.md](template.md).
- **Status** is one of `Proposed`, `Accepted`, `Rejected`, `Deprecated`, `Superseded by NNNN`.
- Do not edit an accepted ADR to change its decision. Write a new ADR that supersedes it.
- Prefer measured evidence (benchmarks, tests) to opinion when evidence is available.

## Index

| ADR | Title | Status |
|---|---|---|
| [0001](0001-record-architecture-decisions.md) | Record architecture decisions | Accepted |
| [0002](0002-rust-as-primary-runtime-language.md) | Rust for the runtime, Python for AI and models | Accepted |
| [0003](0003-self-contained-observability-stack.md) | Self-contained observability stack (no Grafana, no mandatory OpenTelemetry) | Accepted |
| [0004](0004-host-model-memory-budget.md) | Host model memory budget of 100 MB | Accepted |
| [0005](0005-single-monorepo-under-apache-2-0.md) | One monorepo, licensed under Apache-2.0 | Accepted |
| [0006](0006-ship-small-models-with-the-install.md) | Ship the small models with the install; connect only the Reasoner | Accepted |
| [0007](0007-models-and-detectors-as-observers.md) | Models and statistical detectors are observers | Accepted |
| [0008](0008-cloud-native-agent-contract.md) | Cloud-native agent contract: stdout, status file, offline detection, host paths | Accepted |
| [0009](0009-toml-configuration.md) | TOML configuration with strict keys and per-key defaults | Accepted |
| [0010](0010-principles-for-autonomous-operation.md) | Principles for autonomous operation | Accepted |
| [0011](0011-explicit-data-quality-and-capability-registry.md) | Explicit data quality and the capability registry | Accepted |
| [0012](0012-agents-separate-from-sensing.md) | Agents are separate from sensing and evaluation | Proposed |
| [0013](0013-host-and-intelligence-planes.md) | Host plane, intelligence plane and execution plane | Proposed |
| [0014](0014-reasoning-separate-from-execution.md) | Reasoning is separate from execution, with an independent policy engine | Accepted |
| [0015](0015-model-providers-data-classes-and-egress.md) | Model providers, data classes and egress control | Proposed |
| [0016](0016-traces-as-the-input-of-the-analysis.md) | Traces as the input of the analysis | Accepted |
| [0017](0017-container-names-from-the-runtime-socket.md) | Container names from the runtime socket, off by default (an exception to point 5 of ADR 0008) | Proposed |
| [0018](0018-operator-authority-in-a-policy-file.md) | The operator's authority is written in a policy file that the agent cannot write | Accepted |
| [0019](0019-interactive-setup-in-the-cli.md) | Guided setup is a command of the binary, not an install script | Proposed |
| [0020](0020-process-control-through-the-status-file.md) | Process control through the status file | Proposed |
| [0021](0021-model-pack-next-to-the-binary.md) | The model pack ships as files next to the binary | Proposed |
| [0022](0022-governor-and-source-schedules.md) | A governor, cost classes and a schedule for each source | Accepted |
| [0023](0023-bounded-flow-tiers-and-self-limiting-tests.md) | Bounded sink queues, history tiers, saved baselines and tests that find unbounded structures | Accepted |
| [0024](0024-configuration-reload.md) | Reload the configuration on SIGHUP and keep the last good one | Accepted |
| [0025](0025-event-driven-sources-with-polled-reconciliation.md) | Event-driven sources with polled reconciliation | Accepted |
| [0026](0026-context-sources-beyond-the-kernel.md) | Context sources beyond the kernel | Accepted |
| [0027](0027-ebpf-not-built-until-it-can-be-compiled-and-run.md) | eBPF is not built until it can be compiled and run | Accepted |
| [0028](0028-entity-graph-and-attribution.md) | A bounded temporal entity graph fed by scans, with observed and inferred edges apart | Accepted |
| [0029](0029-typed-read-only-probes-on-a-recording-filesystem-handle.md) | Typed read-only probes over a recording filesystem handle | Accepted |
| [0030](0030-investigation-by-information-gain-over-generic-mechanisms.md) | Investigation by expected information gain over generic mechanisms | Accepted |
| [0031](0031-providers-and-credential-references.md) | Providers, roles and credential references in a strict providers file | Accepted |
| [0032](0032-thin-adapters-on-one-http-client.md) | Thin provider adapters on one blocking HTTP client | Accepted |
| [0033](0033-gguf-through-a-supervised-llama-server.md) | Local GGUF models through a supervised llama-server | Accepted |
| [0034](0034-session-store-and-audit-key-custody.md) | Sessions are append-only logs and the audit log is a keyed chain whose key the host cannot read back | Accepted |
| [0035](0035-policy-language-tool-schemas-and-provenance.md) | The policy language, the typed tools and the provenance of arguments | Accepted |
| [0036](0036-executor-catalog-and-authority.md) | The executor's first catalog is four actions that need no root shell, behind an Authority | Accepted |
| [0037](0037-feature-spec-pack-v2-and-shadow-mode.md) | A versioned feature specification, pack schema 2 and shadow mode | Accepted |
| [0038](0038-inference-runtime-and-compact-architectures.md) | Inference runtime and compact architectures, decided by measurement | Accepted |
| [0039](0039-dataset-cards-trajectories-and-training-pipelines.md) | Dataset cards, trajectory files and the training pipelines of the language model | Accepted |
| [0040](0040-hub-wire-protocol.md) | Hub wire protocol: framed Protobuf messages over mutually authenticated TLS 1.3 | Accepted |
| [0041](0041-hub-credentials-and-enrollment.md) | Hub credentials: a private CA, one-time enrollment tokens and certificates bound to a tenant | Accepted |
| [0042](0042-hub-store.md) | Hub store: SQLite with the tenant in every key | Accepted |
| [0043](0043-distribution-trust.md) | Distribution trust: signed packs and pinned pulls | Accepted for signed model packs and pinned pulls |
| [0044](0044-redaction-and-sampling-crate.md) | Redaction, fingerprinting and sampling in their own crate | Accepted |
| [0045](0045-confinement-profiles.md) | Opt-in confinement profiles, applied from outside | Accepted for the profile files |
| [0046](0046-code-intelligence-without-a-git-library.md) | Code intelligence: our own Git reader, tree-sitter symbols and confined patches | Accepted |
| [0047](0047-tiered-sandbox-without-unsafe-code.md) | A tiered sandbox built without `unsafe` code | Accepted |
| [0048](0048-mcp-client-and-read-only-server.md) | The MCP client with pinned descriptions and a read-only MCP server | Accepted |
| [0049](0049-lab-injects-only-what-it-starts-on-a-marked-host.md) | The Lab injects only what it starts, on a host that is marked and does not look like a server | Accepted |
| [0050](0050-the-benchmark-is-data-with-held-out-splits.md) | The benchmark is a set of data files with held-out splits and an honest status | Accepted |
| [0051](0051-overhead-chaos-and-portability-are-measured-by-the-lab-crate.md) | Overhead, chaos and portability are measured by the Lab crate and judged on intervals | Accepted |

## Still open

The decisions that governed the first wave of the intelligence and execution work are written and listed above. These are still open, and each needs its own ADR, or the acceptance of a proposed one, before the work it governs starts. The [roadmap](../roadmap.md#adrs) says which milestone each one gates.

- eBPF collection, which waits for a build environment that can compile and load a program ([ADR 0027](0027-ebpf-not-built-until-it-can-be-compiled-and-run.md)), and journald and D-Bus ([ADR 0026](0026-context-sources-beyond-the-kernel.md)).
- The Coder role, the Reasoner role and the Console, which have no ADR yet.
- The Hub: a read API over the network beyond the local one, and horizontal scaling. gRPC was rejected for now in [ADR 0040](0040-hub-wire-protocol.md).
- Release signing of binaries and images in CI. [ADR 0043](0043-distribution-trust.md) decides it, and no signed release exists to verify it against.
- TLS and OAuth for the MCP server and Kubernetes events, which [ADR 0048](0048-mcp-client-and-read-only-server.md) leaves out.
- Where the model pack lives ([ADR 0021](0021-model-pack-next-to-the-binary.md)), where the first-run setup lives ([ADR 0019](0019-interactive-setup-in-the-cli.md)) and how the agent is controlled ([ADR 0020](0020-process-control-through-the-status-file.md)): the three are built and still marked Proposed.
