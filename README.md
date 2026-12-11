# Sysora

**Autonomous infrastructure intelligence for Linux servers.**

> **Status: proposal.** Sysora is a technical proposal, not an existing implementation. There is no released code, CLI, model or package yet. Every performance figure in this repository is an experimental *target*, not a result. See [docs/roadmap.md](docs/roadmap.md) for what is planned and in what order.

Sysora is a planned open-source, local-first, cloud-independent platform that turns Linux servers into a network of distributed intelligence. It aims to continuously observe hosts, predict failures, diagnose root causes, propose and (when explicitly authorized) execute remediations, verify the outcome, and communicate incidents — while connecting infrastructure signals to source code without ever changing production arbitrarily.

It is also meant to be a showcase of applied engineering: systems programming, applied ML, model training, big-data pipelines, local inference, security and reproducible research. It is explicitly **not** an LLM wrapper.

## Core principles

- **Rust for the runtime.** Daemon, CLI, collection, processing, gateway, orchestration and security are Rust. Python is used only for data preparation, training, evaluation and model export. The npm SDK may contain a minimal JS/TS layer.
- **Self-contained.** No Grafana, Prometheus, OpenTelemetry Collector, Loki, Kafka or cloud service is required. Sysora collects, stores, detects and shows incidents on its own ([ADR 0003](docs/adr/0003-self-contained-observability-stack.md)).
- **OpenTelemetry is optional.** Installing Sysora must produce value without instrumenting applications.
- **No mandatory LLM per host.** A single shared central model (for example a quantized ~4B model), a self-hosted endpoint, or an optional external API. Sysora also works with no LLM at all.
- **Small models included.** The install ships every small model and works offline from the first start. The only model-related setup is connecting the optional large model ([ADR 0006](docs/adr/0006-ship-small-models-with-the-install.md)).
- **Lightweight local agent**, including Ubuntu hosts with 4 GB RAM. Applications never depend on the agent to function.
- **No external data upload by default.**
- **Progressive autonomy.** Typed actions, least privilege, auditing, and human approval for high-risk actions. Default level is observe-only.

## Architecture at a glance

```mermaid
flowchart TD
  A[Linux / applications / containers] --> B[Sysora Agent - Rust]
  B --> C[Normalization, aggregation, ring buffer]
  C --> D[Micro-agents: ML and statistics]
  D --> E[Structured incident]
  E --> F[Sysora Hub: gateway and correlation]
  F --> G[Investigation orchestrator]
  G --> H[Central local LLM or optional API]
  H --> I[Typed action plan]
  I --> J[Independent policy engine]
  J --> K[Restricted executor or code sandbox]
  K --> L[Verification, audit, notification]
  L --> M[Dataset of validated experiences]
```

Details in [docs/architecture.md](docs/architecture.md).

## Planned CLI (conceptual — does not exist yet)

```bash
npm install -g sysora
sysora init
sysora agent start
sysora status
sysora diagnose
sysora incidents
sysora models list
sysora models pull reasoner-4b
sysora hub start
sysora doctor
sysora stop
```

## Documentation

| Document | Contents |
|---|---|
| [docs/vision.md](docs/vision.md) | Goals, non-goals, principles and the central research question |
| [docs/architecture.md](docs/architecture.md) | Components, data flow, Hub, scaling and failure behavior |
| [docs/observability.md](docs/observability.md) | Data sources, the event pipeline and adaptive observability |
| [docs/models.md](docs/models.md) | Micro-agents, model tiers, the 100 MB host budget, training and publication |
| [docs/third-party-models.md](docs/third-party-models.md) | License review of candidate third-party models, pinned revisions and usage patterns |
| [docs/security.md](docs/security.md) | Autonomy levels, remediation safety, threat model and privacy |
| [docs/distribution.md](docs/distribution.md) | Release channels, npm/binary packaging, license proposal and install safety |
| [docs/roadmap.md](docs/roadmap.md) | Milestones v0.1 → v0.8+ with delivery criteria |
| [docs/adr/](docs/adr/) | Architecture Decision Records |
| [CONTRIBUTING.md](CONTRIBUTING.md) | Commit and documentation conventions |

The original (Portuguese) specification that these documents are derived from is kept in [Sysora.md](Sysora.md).

## Open items

- Availability of the name **Sysora** on package registries, domains and trademarks has **not** been verified.
- Sysora's own code and documentation are licensed under Apache-2.0 ([LICENSE](LICENSE), [ADR 0005](docs/adr/0005-single-monorepo-under-apache-2-0.md)). Dependency, model and dataset licenses are **not** reviewed yet and must be before a release.
- Model candidates and external datasets must have their licenses and current revisions verified before use.
