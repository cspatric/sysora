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
| [0014](0014-reasoning-separate-from-execution.md) | Reasoning is separate from execution, with an independent policy engine | Proposed |
| [0015](0015-model-providers-data-classes-and-egress.md) | Model providers, data classes and egress control | Proposed |
| [0016](0016-traces-as-the-input-of-the-analysis.md) | Traces as the input of the analysis | Accepted |
| [0017](0017-container-names-from-the-runtime-socket.md) | Container names from the runtime socket, off by default (an exception to point 5 of ADR 0008) | Proposed |
| [0018](0018-operator-authority-in-a-policy-file.md) | The operator's authority is written in a policy file that the agent cannot write | Proposed |
| [0019](0019-interactive-setup-in-the-cli.md) | Guided setup is a command of the binary, not an install script | Proposed |
| [0020](0020-process-control-through-the-status-file.md) | Process control through the status file | Proposed |
| [0021](0021-model-pack-next-to-the-binary.md) | The model pack ships as files next to the binary | Proposed |

## Planned

The v0.1 observer agent exists (see the [roadmap](../roadmap.md#v01--observer-agent)). These decisions are still open, and each needs its own ADR before the work it governs starts. The [roadmap](../roadmap.md#adrs) says which milestone each one gates.

- Collection beyond procfs, sysfs and cgroup v2: eBPF, journald and netlink.
- Inference runtime and model formats beyond dense networks (GRU, TCN, ONNX), and what counts toward the memory budget. [ADR 0002](0002-rust-as-primary-runtime-language.md), [ADR 0004](0004-host-model-memory-budget.md) and [ADR 0007](0007-models-and-detectors-as-observers.md) leave these open.
- Wire protocol between agents and the Hub: gRPC and Protobuf with mutual TLS.
- Provider adapters, thin ones or a multi-provider crate, and the in-process GGUF engine.
- The session store and the custody of the audit signing key.
- The policy language, and where the policy engine is enforced. [ADR 0018](0018-operator-authority-in-a-policy-file.md) proposes where the operator writes the policy and how the file is protected.
- Sandbox backends and their escape test suites.
- MCP: transports, authorization and pinning.
- Distribution: release signing and the npm wrapper. The container image, the static binaries and the systemd unit exist, and model delivery is decided in [ADR 0006](0006-ship-small-models-with-the-install.md), with the place of the pack proposed in [ADR 0021](0021-model-pack-next-to-the-binary.md). [ADR 0019](0019-interactive-setup-in-the-cli.md) proposes where the first-run setup lives.
