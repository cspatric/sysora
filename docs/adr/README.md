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
| [0052](0052-one-forecasting-core-serves-the-detectors-and-predict.md) | One forecasting core serves the detectors and `sysora predict` | Accepted |
| [0053](0053-forecasts-read-the-retention-tiers-after-the-raw-ring-drops-a-point.md) | Forecasts read the retention tiers after the raw ring drops a point | Accepted |
| [0054](0054-sysora-predict-reads-a-recorded-trace-and-never-starts-a-collector.md) | `sysora predict` reads a recorded trace and never starts a collector | Accepted |
| [0055](0055-the-reasoner-is-a-harness-role-over-the-case-file.md) | The Reasoner is a harness role over the case file, linked only behind a feature | Accepted |
| [0056](0056-a-diagnosis-is-claims-that-are-checked-and-a-failure-is-an-escalation.md) | A diagnosis is a set of claims that are checked, and a failure is an escalation | Accepted |
| [0057](0057-the-model-bridge-discovers-capabilities-and-fails-closed.md) | The model bridge discovers capabilities, bounds every call and fails closed | Accepted |
| [0058](0058-diagnoses-are-scored-on-recorded-lab-runs-against-two-baselines.md) | Diagnoses are scored on recorded Lab runs against two baselines that need no model | Accepted |
| [0059](0059-isolated-workspaces-and-what-verified-means.md) | Isolated workspaces, and what "verified" means for a patch | Accepted |
| [0060](0060-locating-code-from-generic-runtime-facts.md) | Locating code from generic runtime facts | Accepted |
| [0061](0061-the-patch-loop-typed-tools-review-and-verifier.md) | The patch loop: typed tools, a deterministic review and a verifier that is code | Accepted |
| [0062](0062-artifacts-and-the-coder-evaluation.md) | Artifacts, delivery without a pull request, and the evaluation of the Coder | Accepted |
| [0063](0063-the-agent-sends-status-and-case-files-through-an-outbound-hook.md) | The agent sends status snapshots and case files through an optional outbound hook | Accepted |
| [0064](0064-notifications-and-opentelemetry-export-are-optional-hub-features.md) | Notifications and OpenTelemetry export are optional Hub features on the provider HTTP client | Accepted |
| [0065](0065-operators-read-the-hub-over-a-second-listener.md) | Operators read the Hub over a second listener, and a Hub authority for the executor is not built | Accepted |
| [0066](0066-journald-and-d-bus-are-approved-sources-with-bounded-exceptions.md) | journald and D-Bus are approved sources, each with bounded exceptions | Accepted |
| [0067](0067-a-small-read-only-d-bus-client-in-the-repository.md) | A small read-only D-Bus client lives in the repository | Accepted |
| [0068](0068-netlink-sock-diag-and-route-groups-use-rustix-without-a-netlink-crate.md) | Netlink socket queries and route groups use `rustix`, without a netlink crate | Accepted |
| [0069](0069-lifecycle-event-sources-keep-counts-and-the-kernel-log-position-is-opt-in.md) | Lifecycle event sources keep counts, and the kernel log position is opt-in | Accepted |
| [0070](0070-a-read-only-sdk-of-the-hub-read-api.md) | A read-only SDK of the Hub read API, with cursor paging and a change feed | Accepted |
| [0071](0071-the-console-is-a-server-rendered-read-only-view-over-the-sdk.md) | The Console is a server-rendered, read-only view over the SDK | Accepted |
| [0072](0072-the-npm-sdk-checks-the-pinned-hub-after-the-handshake.md) | The npm SDK is a dependency-free read-only client that checks the pinned Hub after the handshake | Accepted |
| [0073](0073-per-host-calibration-of-model-alerts-is-opt-in.md) | Per-host calibration of model alerts is opt-in and the pack calibration stays the default | Accepted |
| [0074](0074-an-incident-in-the-warm-up-is-not-learned-and-the-baseline-is-frozen.md) | An incident in the warm-up is kept out of the baseline by taking a minimum, and the baseline is frozen | Accepted |
| [0075](0075-statistics-are-written-in-tree-and-rules-read-them-from-the-ring.md) | The statistics are written in the event engine, and rules read the quantile from the retained points | Accepted |
| [0076](0076-a-user-service-and-in-place-log-rotation.md) | A user service and in-place log rotation for an agent without root | Accepted |

## Still open

The decisions that governed the first wave of the intelligence and execution work are written and listed above. These are still open, and each needs its own ADR, or the acceptance of a proposed one, before the work it governs starts. The [roadmap](../roadmap.md#adrs) says which milestone each one gates.

- eBPF collection, which waits for a build environment that can compile and load a program ([ADR 0027](0027-ebpf-not-built-until-it-can-be-compiled-and-run.md)). Journald and D-Bus are decided by [ADR 0066](0066-journald-and-d-bus-are-approved-sources-with-bounded-exceptions.md) and [ADR 0067](0067-a-small-read-only-d-bus-client-in-the-repository.md).
- The Console beyond a read-only view on loopback: authentication, TLS, several tenants and live updates. [ADR 0071](0071-the-console-is-a-server-rendered-read-only-view-over-the-sdk.md) leaves them out.
- The Hub: executor authority and horizontal scaling. gRPC was rejected for now in [ADR 0040](0040-hub-wire-protocol.md), and [ADR 0065](0065-operators-read-the-hub-over-a-second-listener.md) says why operators read it over a second listener.
- Release signing of binaries and images in CI. [ADR 0043](0043-distribution-trust.md) decides it, and no signed release exists to verify it against.
- TLS and OAuth for the MCP server and Kubernetes events, which [ADR 0048](0048-mcp-client-and-read-only-server.md) leaves out.
- Where the model pack lives ([ADR 0021](0021-model-pack-next-to-the-binary.md)), where the first-run setup lives ([ADR 0019](0019-interactive-setup-in-the-cli.md)) and how the agent is controlled ([ADR 0020](0020-process-control-through-the-status-file.md)): the three are built and still marked Proposed.
