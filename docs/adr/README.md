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

## Planned

The v0.1 observer agent exists (see the [roadmap](../roadmap.md#v01--observer-agent)). These decisions are still open and each needs its own ADR before the work it governs starts:

- Collection strategy beyond procfs, sysfs and cgroup v2: eBPF, and journald. The v0.1 collectors read procfs, sysfs and cgroup v2 only.
- Wire protocol: gRPC/Protobuf with mTLS, between agents and the Hub.
- Security model: autonomy levels, policy engine and executor.
- Distribution model: release signing and the npm wrapper. The container image, the static binaries and the systemd unit exist, and model delivery is decided in [ADR 0006](0006-ship-small-models-with-the-install.md).
- Inference runtime and model formats beyond dense networks (GRU, TCN, ONNX), and what counts toward the memory budget. [ADR 0002](0002-rust-as-primary-runtime-language.md), [ADR 0004](0004-host-model-memory-budget.md) and [ADR 0007](0007-models-and-detectors-as-observers.md) leave these open.
