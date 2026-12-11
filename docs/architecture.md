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

## Self-contained by design

Sysora must work end to end **without Grafana, Prometheus, an OpenTelemetry Collector, Loki, Tempo, Elasticsearch, Kafka or any cloud service.** Nothing in the default install path may require them. The decision is recorded in [ADR 0003](adr/0003-self-contained-observability-stack.md).

| Need | Typical external stack | Sysora built-in answer |
|---|---|---|
| Collect host signals | node_exporter, OTel Collector, Fluent Bit | Agent collectors read procfs, sysfs, cgroups v2, PSI, journald and systemd directly, plus eBPF when available |
| Transport | OTLP, remote_write, Kafka | Sysora's own gRPC/Protobuf protocol over mTLS, with a bounded on-disk spool |
| Storage | Prometheus TSDB, Loki, Elasticsearch | Agent: in-memory ring buffer + bounded spool. Hub: embedded store (SQLite for incidents and metadata, Parquet for evidence and rollups) |
| Detection and alerting | Alertmanager rules, Grafana alerts | Micro-agents and statistical detectors on the host; deduplication and correlation in the Hub |
| Dashboards | Grafana | **Sysora Console** served by the Hub, and the CLI (`sysora status`, `sysora incidents`) |
| Notifications | Alertmanager | Webhooks, Slack, Teams, email (all optional) |
| Diagnosis | A human reading dashboards | Investigation orchestrator with typed read-only tools, plus an optional LLM |

Notes:

- The Hub receives **summaries and incident evidence, not the raw stream**, so an embedded store is a reasonable starting point. This must be validated by measurement; ClickHouse remains an optional upgrade for large scale.
- The Console is proposed to be served from the Hub binary itself (static assets embedded), so there is nothing extra to deploy. This is a design intent, not a decision yet.
- A read API on the Hub lets third parties build their own views if they want to. That is an option, never a dependency.

Optional integrations, never required and not part of the MVP: OTLP ingest of traces and exceptions, SDKs, webhooks, ClickHouse / Arrow / Kafka at large scale.

## Deployment view

```mermaid
flowchart LR
  subgraph HOST1["Host 1"]
    APP1["Applications<br/>(never depend on the agent)"]
    AG1["Sysora Agent<br/>collectors + Nano + ring buffer"]
    SP1[("Bounded<br/>local spool")]
    EX1["Restricted executor<br/>(separate, least privilege)"]
    APP1 -. observed by .-> AG1
    AG1 --- SP1
  end

  subgraph HOSTN["Host N"]
    AGN["Sysora Agent"]
    EXN["Restricted executor"]
  end

  subgraph HUB["Sysora Hub (single Rust service)"]
    GW["gRPC gateway<br/>mTLS, host identity"]
    COR["Correlation and<br/>deduplication"]
    ORC["Investigation<br/>orchestrator"]
    POL["Policy engine"]
    ST[("Embedded store<br/>SQLite + Parquet")]
    CON["Console + API"]
  end

  LLM["Central LLM endpoint<br/>llama.cpp (optional)"]
  EXT["External LLM API<br/>(optional, off by default)"]
  OP["Operator<br/>CLI / Console"]

  AG1 -- "summaries, incidents" --> GW
  AGN -- "summaries, incidents" --> GW
  GW --> COR --> ORC
  COR --> ST
  ORC --> ST
  ORC --> LLM
  ORC -. "only if configured" .-> EXT
  ORC --> POL
  POL -- "approved action" --> EX1
  POL -- "approved action" --> EXN
  CON --> ST
  OP --> CON
```

Where the policy engine is enforced (Hub only, host only, or both) is an **open question** for the security ADR. Enforcing on the host as well would limit the damage of a compromised Hub.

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

Models, and which of them run on hosts versus centrally, are described in [models.md](models.md).

## Inside the agent

```mermaid
flowchart TD
  INIT["Agent start"] --> CAP{"eBPF supported<br/>and permitted?"}
  CAP -- yes --> EBPF["Selected eBPF probes (Aya)"]
  CAP -- no --> FALL["Fallback: procfs, cgroups, PSI, journald"]

  subgraph SRC["Collectors"]
    PROC["procfs / sysfs / cgroups v2 / PSI"]
    LOGS["journald and log files"]
    SYSD["systemd, Docker / containerd"]
    HEALTH["HTTP health checks"]
    OTLP["OTLP receiver (optional)"]
  end

  EBPF --> NORM
  FALL --> NORM
  SRC --> NORM["Normalize"]
  NORM --> RED["Redact secrets"]
  RED --> WIN["Window aggregation"]
  WIN --> FP["Log fingerprints and dedup"]
  FP --> FEAT["Features"]
  FEAT --> RB[("Ring buffer<br/>~15 min, bounded")]
  FEAT --> NANO["Nano micro-agents<br/>statistics + ML"]
  NANO --> EVID["Evidence package"]
  EVID --> INC["Structured incident"]
  INC --> OUT["Spool and send to Hub"]
  RB -. evidence refs .-> EVID
```

Every stage is bounded: channels, buffers and the spool have fixed limits, and dropped data is **counted**, never silently lost.

## Incident flow

1. The agent collects signals and normalizes them (see [observability.md](observability.md)).
2. Micro-agents detect an anomaly or a predicted risk and emit a **structured incident** with an evidence package.
3. The Hub deduplicates and correlates incidents across hosts, deploys and dependencies, grouping alerts that share a cause.
4. The orchestrator builds a **small context packet** and asks the LLM to investigate using typed, read-only tools.
5. The LLM returns hypotheses with verifiable evidence, uncertainty and next steps — and, if warranted, a **typed action plan**.
6. The **policy engine** (independent of the LLM) validates the plan against the configured autonomy level.
7. A **restricted executor** performs the approved action with least privilege.
8. The system **verifies** the outcome (health, error rate, p95, memory, availability), audits it, notifies, and stores the episode for future datasets.

```mermaid
sequenceDiagram
  autonumber
  participant AG as Agent (host)
  participant HUB as Hub (gateway + correlation)
  participant ORC as Orchestrator
  participant LLM as LLM (optional)
  participant POL as Policy engine
  participant EX as Restricted executor
  participant OP as Operator

  AG->>HUB: Structured incident + evidence refs
  HUB->>HUB: Deduplicate and correlate
  HUB->>ORC: Incident group
  ORC->>LLM: Small context packet
  loop Read-only investigation
    LLM->>ORC: Call typed tool (get_process_metrics ...)
    ORC->>HUB: Fetch bounded evidence
    HUB-->>ORC: Limited data
    ORC-->>LLM: Tool result
  end
  LLM-->>ORC: Hypotheses, evidence, typed action plan
  ORC->>POL: Validate plan
  alt Not allowed at this level
    POL-->>OP: Recommendation only
  else Needs approval (L3)
    POL->>OP: Request approval
    OP-->>POL: Approve or reject
  else Pre-authorized (L4)
    POL->>EX: Approved typed action
  end
  EX->>AG: Perform action, then verify
  AG-->>HUB: Before/after verification
  HUB-->>OP: Notify with evidence, action, result
```

If no LLM is configured, steps 4–5 are skipped: the system still detects, correlates, notifies and recommends from statistics and ML alone.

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
- **LLM options:** a local central endpoint (llama.cpp), an endpoint you run, an explicitly configured external API, or no LLM. The Reasoner is configured on the Hub only; agents never contact it ([ADR 0006](adr/0006-ship-small-models-with-the-install.md)).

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

```mermaid
flowchart TD
  S["Agent running on host"] --> H{"Hub reachable?"}
  H -- yes --> N["Normal path:<br/>send incidents, receive authorizations"]
  H -- no --> L["Keep collecting and detecting locally"]
  L --> SP["Spool incidents on disk<br/>(bounded, drop and count when full)"]
  L --> A{"Action needs remote<br/>authorization?"}
  A -- yes --> F["Fail safe:<br/>do not execute"]
  A -- no --> LO["Only strictly local,<br/>pre-authorized actions"]
  SP --> R{"Hub back?"}
  R -- yes --> FL["Flush spool with idempotent retries"]
  R -- no --> SP
```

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
