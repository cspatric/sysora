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

## Planned

These decisions are expected before or alongside v0.1 (see [roadmap](../roadmap.md)):

- Collection strategy: eBPF with procfs/journald fallback.
- Wire protocol: gRPC/Protobuf with mTLS.
- Security model: autonomy levels, policy engine and executor.
- Distribution model: binaries, the npm wrapper and release signing. Model delivery is decided in [ADR 0006](0006-ship-small-models-with-the-install.md).
