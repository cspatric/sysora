# Architecture

> Proposal. Component names and boundaries are a starting point to be refined through [ADRs](adr/README.md).

## Overview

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

The design splits work by cost and trust:

- **Per host (cheap, always on):** collection, aggregation and compact detectors run inside one Rust daemon.
- **Centrally (expensive, on demand):** correlation and LLM reasoning run only on *incidents*, never on the raw event stream.
- **Separately (privileged, constrained):** execution is isolated from reasoning and gated by an independent policy engine.

## Components

| Component | Role |
|---|---|
| **Sysora Core (Agent)** | Per-host daemon: collection, normalization, redaction, windows, local detection, evidence packaging. |
| **Sysora Nano** | Compact micro-agents (memory, storage, network, process, application) running inside the agent. |
| **Sysora Predictor** | Temporal model for failure and time-to-event prediction. |
| **Sysora Reasoner / Cortex** | Specialized LLM (1.5B–4B) for diagnosis and tool calling. Has no authority of its own. |
| **Sysora Verifier** | Classifier estimating the success chance or risk of a proposed action. Does not replace deterministic policy, tests or approval. |
| **Sysora Hub** | Gateway, cross-host correlation, investigation orchestration. |
| **Sysora Lab** | Isolated, reproducible fault-injection environment that produces labeled data. |
| **Sysora Bench** | Benchmark suite and methodology. |
| **Sysora SDK / Console** | Subscribe to predictions and incidents; inspect evidence, risk, action and before/after history. |

Models are described in [models.md](models.md).

## Incident flow

1. The agent collects signals and normalizes them (see [observability.md](observability.md)).
2. Micro-agents detect an anomaly or a predicted risk and emit a **structured incident** with an evidence package.
3. The Hub deduplicates and correlates incidents across hosts, deploys and dependencies, grouping alerts that share a cause.
4. The orchestrator builds a **small context packet** and asks the LLM to investigate using typed, read-only tools.
5. The LLM returns hypotheses with verifiable evidence, uncertainty and next steps — and, if warranted, a **typed action plan**.
6. The **policy engine** (independent of the LLM) validates the plan against the configured autonomy level.
7. A **restricted executor** performs the approved action with least privilege.
8. The system **verifies** the outcome (health, error rate, p95, memory, availability), audits it, notifies, and stores the episode for future datasets.

### Example context packet

The LLM receives a compact summary, not raw telemetry:

```json
{
  "host": "prod-api-03",
  "service": "queue-worker",
  "incident": "suspected_memory_leak",
  "observations": {
    "rss_start_mb": 320,
    "rss_now_mb": 1850,
    "growth_mb_min": 51,
    "traffic_stable": true,
    "recent_deploy": true
  },
  "evidence_refs": ["metrics:123", "logs:456", "deploy:789"]
}
```

### Typed read-only tools (candidate set)

`get_process_metrics`, `get_log_samples`, `get_traces` (when available), `get_recent_commits`, `get_file_content` (authorized sandbox), `get_dependencies`.

Every tool limits scope, time window, data volume and tokens. Logs and file contents are treated as **untrusted data** and may contain prompt injection.

## The Hub

- **Transport:** gRPC/Protobuf over mTLS.
- **Identity:** per-host identity, revocation, authentication and tenant isolation.
- **Resilience:** compressed batches, bounded on-disk spool, idempotent retries, bounded queues.
- **Correlation:** windows, deploys and cross-machine dependencies; group alerts with the same cause.
- **Reuse:** consult similar past investigations without assuming the cause is identical.
- **LLM options:** a local central endpoint (llama.cpp), an explicitly configured external API, or no LLM.

## Scaling

Example: 20 Ubuntu servers, each with one Rust daemon containing compact micro-agents, and one Hub. A single shared LLM serves **incidents**, not the raw flow.

Scale depends on incident rate, context size, tokens/s and concurrency — not merely on server count. To avoid inference storms the Hub uses:

- priority queues,
- per-host quotas,
- global deduplication,
- deadlines,
- caps on the number of LLM calls.

## Failure behavior

| Failure | Expected behavior |
|---|---|
| Hub unreachable | Local collection and local alerts continue. Actions that need remote authorization **fail safe** (are not executed). Dangerous corrections are not attempted. |
| Agent crashes or is stopped | Applications are unaffected; they must never depend on the agent. |
| Spool or queue full | Drop with accounting; data loss is counted and reported. |
| eBPF ring buffer overflow | Events can be lost; losses are measured. |
| LLM unavailable | Fall back to statistical/ML detection and recommendations without LLM reasoning. |
| Verification fails after an action | Stop and escalate; do not keep acting. |

## Technology candidates

Rust/Tokio, Aya (eBPF), tonic/prost (gRPC), serde, rustls, tracing, ONNX Runtime or tract/Candle (inference), llama.cpp (central LLM), Arrow/Parquet, SQLite; Python/PyTorch/Transformers/PEFT for training; Wasmtime for isolated plugins (future).

Dependencies and footprint must be evaluated before being fixed. A tensor runtime must not be reimplemented from scratch without a research hypothesis.

No Kafka or Flink in the MVP: SQLite or a local spool plus gRPC are sufficient initially. ClickHouse, Arrow/Parquet, Kafka/Redpanda/Flink and object storage are optional for large scale.

## Repository layout (proposed)

```text
sysora/
  Cargo.toml
  crates/
    cli/ agent/ collectors/ ebpf/ telemetry/ event-engine/
    nano/ inference/ adaptive-sampling/ protocol/ gateway/
    hub/ correlation/ context-builder/ llm-orchestrator/
    policy-engine/ remediation/ security/ sdk/
  packages/
    npm-cli/ npm-sdk/
  ml/
    datasets/ preprocessing/ predictor/ nano/ reasoner/
    verifier/ fine-tuning/ quantization/ evaluation/
  lab/
  benchmarks/
  docs/
  tests/
  .github/workflows/
```

This layout is a proposal; only `docs/` exists today.
