# Architecture

> Proposal. Component names and boundaries are a starting point to be refined through [ADRs](adr/README.md). The per-host agent is built, and so are the Hub, the model providers, the harness, the code tools and the Lab, in part and behind Cargo features that are off by default. [Implementation status](#implementation-status) says which parts exist, and the rest of this page describes design intent that is Conceptual unless it says otherwise.
>
> Direction update. The [autonomy architecture](autonomy.md), the [agent runtime](agent-runtime.md) and [Modules](modules.md) extend this page with a perception layer, an entity graph, host agents, model providers, a Coder and an execution plane, as proposals that wait for approval. Where they differ from what follows, they are the newer proposal, and this page is updated when they are accepted. Its "micro-agents" are the Nano models of those documents.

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

## Implementation status

The v0.1 release line builds the per-host part of the first diagram, up to the structured incident. The incident leaves the agent as a JSON line record on stdout or in a rotating file, because the default agent sends nowhere. A build with the `uplink` feature can also send status snapshots and case files to a Hub.

| Part of the design | In v0.1 | Where |
|---|---|---|
| Collection from procfs, sysfs, cgroups v2 and PSI | Implemented: 13 collectors | `crates/collectors` |
| Normalization, bounded windows, trends | Implemented | `crates/telemetry`, `crates/event-engine` |
| Detectors on the host | Implemented as observers: threshold, forecast, anomaly and shift, with 47 default rules | `crates/observers` |
| Compact models on the host | The model pack format, the loader, the checks and the inference are implemented and tested with synthetic weights. A first pack of three Nano models, `sysora-trained`, ships, with Lab evidence only | `crates/models`, `ml/`, `models/` |
| Structured incident | Implemented as records | `crates/observers`, `crates/agent` |
| Offline detection of the environment | Implemented | `crates/cloud`, `crates/host` |
| The `sysora` command line | `init`, `agent`, `service`, `stop`, `run`, `snapshot`, `status`, `incidents`, `diagnose`, `health`, `doctor`, `config`, `models`, `replay`, `trace`, `completions` and `version`, and a menu on a first run. `init` asks only for the settings that the agent reads today. `agent start` and `stop` run and stop a background agent, which they find through the status file, and `service` installs the agent as a systemd service of the user, without root. `incidents` reads what the agent wrote, and `diagnose` runs a short check of the host | `crates/cli`, `crates/prompt` |
| Journal and systemd units | Built as the optional collectors `journal` (one `journalctl` call) and `systemd-units` (a read-only D-Bus client), behind the features `journal` and `dbus`, which the releases do not enable, see [ADR 0066](adr/0066-journald-and-d-bus-are-approved-sources-with-bounded-exceptions.md) | |
| eBPF and runtime collectors | Conceptual. eBPF is not built because the build environment cannot compile and load a program, see [ADR 0027](adr/0027-ebpf-not-built-until-it-can-be-compiled-and-run.md) | |
| Optional collectors for kernel log, network depth, units, hardware, HTTP checks and Git metadata, and event-driven sources | Opt-in through `collectors.optional`. The event sources are a library that the agent does not start yet | `collectors` |
| Redaction, log fingerprints, adaptive sampling, egress policy | Implemented (`[privacy]`, `[sampling]`, `sysora redact`) and measured on a synthetic corpus only | `crates/redact` |
| Hub, framed protocol over mTLS, bounded spool, embedded store | Implemented behind the `uplink` and `hub` cargo features, see [the Hub](hub.md). The agent can send its status and case files (off by default), and operators read one tenant over a second mutual-TLS listener. Not built: gRPC (rejected in [ADR 0040](adr/0040-hub-wire-protocol.md)), the local API over the network, a Hub authority for the executor, horizontal scaling | `crates/protocol`, `crates/transport`, `crates/spool`, `crates/uplink`, `crates/hub` |
| Notifications, OpenTelemetry export | Implemented as optional Hub features `notify` and `otel` (webhook, Slack, Teams, PagerDuty; OTLP/HTTP JSON), see [the Hub](hub.md#notifications). Not built: email, an OTLP sink in the agent, export of host series, and proof of delivery to the real services | `crates/notify`, `crates/otel` |
| Entity graph, typed read-only probes and a bounded on-host investigation of open incidents | Implemented, off by default. The E9 criterion on cost is not met, see [investigation](investigation.md) | `crates/graph`, `crates/probes`, `crates/cognition` |
| Hub-side investigation orchestrator, Reasoner model, Verifier model | The Reasoner is built as a harness role and the command `sysora reason`, see [Investigation](investigation.md#the-reasoner), and it runs where an operator runs it, not on a Hub. The project trained no Reasoner or Verifier model. The Hub-side orchestrator is Conceptual. The harness has a version 1 verifier as a library | |
| Policy engine, typed tools, audit chain, harness, restricted executor | Built as libraries behind the `harness` feature, not wired into the agent. The executor has four actions with dry run and rollback, and nothing acts until the operator writes a policy file, see [security](security.md#built-so-far) | `crates/policy`, `crates/tool`, `crates/audit`, `crates/harness`, `crates/executor` |
| Model providers and credential references | Built behind the `intelligence` feature: OpenAI-compatible endpoints, Ollama, Anthropic, Bedrock and a supervised GGUF server. No adapter ran against a real service | `crates/provider*`, `crates/secret`, `crates/intelligence` |
| Code intelligence, sandbox, MCP | Built behind the `code`, `sandbox` and `mcp` features, see [sandbox](sandbox.md) | `crates/code`, `crates/sandbox`, `crates/mcp` |
| Console, SDK | Built. `sysora hub console` serves a read-only web view of one tenant on loopback or a Unix socket, see [the Console](console.md). `sysora-sdk` and `@sysora/sdk` are read-only clients of the Hub read API that page it and poll a change feed. The agent links none of them. The npm package is not published | `crates/console`, `crates/sdk`, `packages/sdk` |
| Lab | `sysora-lab` injects the faults of a catalog of 22, 20 of them runnable on a laptop, with unprivileged mechanisms, on a host that is marked disposable, records each run and writes its fault timeline. Two older scripts remain. Two faults of the catalog cannot run on the development laptop, and the virtual machine environments are Conceptual | `crates/lab`, `bench`, `scripts` |
| Bench | The benchmark definition, the baselines B0 to B3 and B7, the metrics, the report generator and the overhead check are built, and a short campaign on one laptop was run. No result exists for the held-out splits or for another host | `bench`, `crates/lab`, `ml/` |
| Trained models beyond the first pack | The reference architectures, the versioned feature specification, the pack schema 2 and shadow mode are built, see [models](models.md). The SFT, QLoRA and DPO entry points exist and were tested only on tiny synthetic data, and the torch training never ran. No model beyond the first pack is trained | `ml/`, `crates/models` |

The [roadmap](roadmap.md) tracks each item against a milestone.

## The agent round

The agent is a loop. One pass is a round, and the code is `Agent::tick` in `crates/agent/src/agent.rs`. This is what the agent does, in order, every `agent.interval`.

```mermaid
flowchart TD
  WAKE["Round starts at a fixed deadline,<br/>every agent.interval"] --> COLLECT["Run the collectors that are due,<br/>each at its own cadence"]
  COLLECT --> VITALS["Add the agent vitals<br/>of the previous round"]
  VITALS --> INGEST["Ingest the samples into<br/>the bounded series store"]

  subgraph PIPE["Pipeline: each observer isolated from the others"]
    TH["Threshold"] --> FO["Forecast"] --> AN["Anomaly"] --> SH["Shift"] --> MO["Models, in manifest order"] --> CU["Custom observers"]
  end

  INGEST --> TH
  CU --> OUTS["Ingest the samples that observers<br/>produced, such as model.score"]
  OUTS --> INC["Incident tracker:<br/>one open incident per domain"]
  INC --> REC["Build finding and incident records<br/>with the resource labels"]
  REC --> PUB["Queue the records for every sink"]
  PUB --> EVICT["Evict series that stopped reporting"]
  EVICT --> GOV["Measure the round and let the<br/>governor change the level"]
  GOV --> STAT["Write the status file atomically"]
  STAT --> NEXT{"Wait for the next deadline.<br/>Stop requested meanwhile?"}
  NEXT -- no --> WAKE
  NEXT -- reload --> RELOAD["Read the configuration again,<br/>apply it whole or keep the last good one"] --> NEXT
  NEXT -- yes --> STOP["Flush the sinks and write the final<br/>status with running set to false"]
```

1. **Collect.** The collectors that are due run in a fixed order over the paths in `[paths]`. Each source has a cost class and a cadence that is a multiple of `agent.interval`, and by default every source runs in every round. A source that the governor paused is reported as paused, never as zero. See [budgets.md](budgets.md#cadence). A collector that fails is logged at `warn` and counted in `agent.collector_errors`, and the others still run. After a failure it is skipped for 1, then 2, then 4 rounds, up to 32. A collector whose data source is missing or cannot be read, and that has never worked, is `unavailable` and is not counted as an error.
2. **Add the vitals.** The agent adds series about itself, such as `agent.tick_duration_seconds` and `agent.open_incidents`. They hold the values of the previous round. See [agent vitals](observability.md#agent-vitals).
3. **Ingest.** All samples go into the series store. The store refuses and counts a sample that is not finite, whose timestamp is older than the last point of its series, or that would add a series beyond `store.max_series`.
4. **Observe.** The pipeline gives every observer an `Update`: the samples of this round and a read-only view of the store. The order is threshold, forecast, anomaly and shift, each only when it has rules, then the models in manifest order, then any observer that an embedding program added. A panic in one observer is caught. After three in a row the observer is disabled and its findings are cleared. See [observers.md](observers.md#fault-isolation).
5. **Ingest what observers produced.** Samples published by observers, such as `model.score`, join the store. Rules see them in the next round.
6. **Track incidents.** Findings that are raised, updated or cleared are grouped into incidents, one open incident per domain. See [incidents and cooldown](observers.md#incidents-and-cooldown).
7. **Publish.** Findings and incident events become records with the resource labels of the host. Every sink has its own bounded queue and its own worker thread, so a slow sink cannot hold the round: when a queue is full the oldest or the newest record is dropped, as `flow.drop` says, and the drop is counted. A sink that fails is counted in `agent.sink_errors_total` and does not stop the others. See [bounded flow](budgets.md#bounded-flow).
8. **Evict.** A series that has not reported for `store.stale_after` is dropped. A finding on it is cleared in the next round, with the summary "stopped reporting".
9. **Govern.** The agent measures its own CPU, memory, round time and queue fill. Over a window of rounds the governor compares them with the budget and moves between the levels Normal, Conserve, Minimal and Safe, which widen the cadences or pause sources by cost class. Every change is a finding and a series. See [the governor](budgets.md#the-governor).
10. **Write the status file.** The file is written atomically, and it names the process of the agent in `pid`. `sysora status` and `sysora health` read it, and `sysora agent start` and `sysora stop` find the agent through it, see [`agent stop` and `stop`](cli.md#agent-stop-and-stop).

The next deadline is the previous deadline plus `agent.interval`, so a slow round does not move the schedule. A round that overruns the interval logs a warning, and the rounds it missed are skipped, not run in a burst. On SIGINT or SIGTERM the agent flushes the sinks, writes a final status with `running` set to false, and exits with status 0. On SIGHUP it reads the configuration again between two rounds, and applies it as a whole or keeps the previous one, see [Reloading the configuration](configuration.md#reloading-the-configuration).

Nothing in the round touches the network in the default build. The round masks secrets in the records when `[privacy]` is on, sends nothing to a Hub unless the `uplink` feature is built and `[hub]` is enabled, and never acts on a finding. Acting is a part of the design that exists only as libraries behind the `harness` feature. The same `Agent` can run inside another program, with extra observers: see [Adding a detector](observers.md#adding-a-detector).

## Self-contained by design

Sysora must work end to end **without Grafana, Prometheus, an OpenTelemetry Collector, Loki, Tempo, Elasticsearch, Kafka or any cloud service.** Nothing in the default install path may require them. The decision is recorded in [ADR 0003](adr/0003-self-contained-observability-stack.md).

| Need | Typical external stack | Sysora built-in answer |
|---|---|---|
| Collect host signals | node_exporter, OTel Collector, Fluent Bit | Agent collectors read procfs, sysfs, cgroups v2, PSI, journald and systemd directly, plus eBPF when available |
| Transport | OTLP, remote_write, Kafka | Sysora's own gRPC/Protobuf protocol over mTLS, with a bounded on-disk spool |
| Storage | Prometheus TSDB, Loki, Elasticsearch | Agent: in-memory ring buffer + bounded spool. Hub: embedded store (SQLite for incidents and metadata, Parquet for evidence and rollups) |
| Detection and alerting | Alertmanager rules, Grafana alerts | Micro-agents and statistical detectors on the host; deduplication and correlation in the Hub |
| Dashboards | Grafana | The read-only **Sysora Console** (`sysora hub console`, one tenant, no live updates, no series), and the CLI (`sysora status`, `sysora incidents`). It replaces no dashboard tool, see [the Console](console.md) |
| Notifications | Alertmanager | Webhooks, Slack, Teams and PagerDuty, optional and off by default; email is not supported |
| Diagnosis | A human reading dashboards | Investigation orchestrator with typed read-only tools, plus an optional LLM |

Notes:

- The Hub receives **summaries and incident evidence, not the raw stream**, so an embedded store is a reasonable starting point. This must be validated by measurement; ClickHouse remains an optional upgrade for large scale.
- The Console is part of the same `sysora` binary as the Hub and runs as a separate process, `sysora hub console`, with its stylesheet embedded, so there is nothing extra to install. It is not served by the listeners of the Hub, because those have no authentication of their own for a browser, see [ADR 0071](adr/0071-the-console-is-a-server-rendered-read-only-view-over-the-sdk.md).
- A read API on the Hub lets third parties build their own views if they want to. That is an option, never a dependency. The Rust and Node SDKs are clients of it, see [ADR 0070](adr/0070-a-read-only-sdk-of-the-hub-read-api.md) and [ADR 0072](adr/0072-the-npm-sdk-checks-the-pinned-hub-after-the-handshake.md).

Optional integrations, never required and not part of the MVP: OTLP ingest of traces and exceptions, webhooks, ClickHouse / Arrow / Kafka at large scale. The read-only SDKs exist, see above.

Status: the default agent has the agent column of this table, from procfs, sysfs, cgroups v2 and PSI. It reads neither journald nor D-Bus unless the optional `journal` and `dbus` features are built in, has no eBPF, and its command-line views are `sysora status`, `incidents`, `diagnose`, `snapshot` and `doctor`. Records go to stdout or to a rotating file. The transport, the spool and the Hub exist behind the `uplink` and `hub` features, see [the Hub](hub.md), and the rest of the table is Conceptual.

## Deployment view

The diagram is the full design. The releases ship only the agent, as one process per host that writes records to stdout or a file. A Hub and an agent that sends to it can be built from the source with the `hub` and `uplink` features, and the Hub image and manifests were not built or run. [Deployment](deployment.md) describes what exists: systemd, containers and a Kubernetes DaemonSet.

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

| Component | Role | In v0.1 |
|---|---|---|
| **Sysora Core (Agent)** | Per-host daemon: collection, normalization, redaction, windows, local detection, evidence packaging. | Implemented as `sysora-agent` and the `sysora` binary, without redaction and without eBPF. |
| **Sysora Nano** | Compact micro-agents (memory, storage, network, process, application) running inside the agent. | The runtime exists. A Nano model is an observer loaded from a model pack. Three trained Nano models, for memory, CPU and storage, ship in `sysora-trained`, with Lab evidence only. |
| **Sysora Predictor** | Temporal model for failure and time-to-event prediction. | Conceptual as a model. The forecast detector gives a statistical time-to-limit estimate today. |
| **Sysora Reasoner / Cortex** | Specialized LLM (1.5B–4B) for diagnosis and tool calling. Has no authority of its own. | Built as a harness role and the command `sysora reason`, behind the `reasoner` feature, with any provider you connect. The project trained no Reasoner model, and nothing was run against a real model. |
| **Sysora Verifier** | Classifier estimating the success chance or risk of a proposed action. Does not replace deterministic policy, tests or approval. | Conceptual as a model. The harness has a version 1 verifier as a library. |
| **Sysora Hub** | Gateway, cross-host correlation, investigation orchestration. | Partly built behind the `hub` feature: the transport, the store, the local and the operator read APIs, notifications and OpenTelemetry export. Correlation and investigation orchestration are Conceptual. |
| **Sysora Lab** | Isolated, reproducible fault-injection environment that produces labeled data. | Partly built: `sysora-lab` injects 20 faults of a catalog of 22 with unprivileged mechanisms on a host that is marked disposable, and records labeled runs. Two scripts remain. The virtual machine environments are Conceptual. |
| **Sysora Bench** | Benchmark suite and methodology. | Partly built: the definition, five baselines, the metrics and the report exist and one laptop campaign was run, see [bench.md](bench.md). The held-out splits and other hosts are Conceptual. |
| **Sysora SDK / Console** | Subscribe to predictions and incidents; inspect evidence, risk, action and before/after history. | Partly built: the SDKs and the Console read hosts, incidents and case files, and the SDKs poll a change feed of incidents. They read only. Predictions, series, action history and before/after are not available to them because the Hub holds none, and nothing subscribes by stream. |

Models, and which of them run on hosts versus centrally, are described in [models.md](models.md). How a model runs as an observer is in [observers.md](observers.md) and in [ADR 0007](adr/0007-models-and-detectors-as-observers.md).

## Inside the agent

This is the target design of the agent. [The agent round](#the-agent-round) is what v0.1 runs. The differences: the default agent has no eBPF, its optional collectors are off, it sends nowhere and has no Hub, and its ring buffer holds one hour per series by default, not 15 minutes.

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

Every stage is bounded: channels, buffers and the spool have fixed limits, and dropped data is **counted**, never silently lost. In v0.1 the series store and the file sink are bounded and their losses are counted. There are no channels and no spool.

## Entity graph

`sysora-graph` holds what the host exposes about what runs on it: processes, cgroups, units, containers, sockets, mounts and configured files, and the relations between them. It is a library at layer L2. It contains no application, framework or product name and no hand-written dependency map, and it is fed only with scans that collectors produce. See [ADR 0028](adr/0028-entity-graph-and-attribution.md).

- **Identity.** A process is its pid and its start time, a cgroup is its inode number, a socket is its network namespace and inode, a mount is its mount namespace and mount id, a file is its device and inode. A reused pid has a new start time and so a new entity, and it never inherits an edge of the old one. A unit or container is derived from the shape of the cgroup path (`*.service`, `*.scope`, a 64-digit identifier) and never from a name list.
- **Observed and inferred edges are apart.** An observed edge is a relation that a scan read: parent of, member of a cgroup, owns a socket, connected to a socket in a namespace that was read, holds a mount or file. An inferred edge is a hypothesis with a score and a method. Queries return them separately, and inferred edges are off by default.
- **Time.** Every edge has a first-seen and last-seen time. An edge that a complete read no longer finds ends, and one that no read confirms for `edge_ttl` (10 minutes by default) expires. Ended edges and entities are kept for `ended_retention` (5 minutes) and then evicted. A timeline ring of the last 8,192 changes answers "what changed".
- **Unknown stays unknown.** Each source records how complete its last scan was: complete, partial with the counts, capped, unavailable with the reason, or never run. A query result carries the gaps of the sources that its relations depend on, so a missing edge is told apart from an unread one.
- **Bounds.** At most 20,000 entities, 100,000 edges, 2,000 inferred edges and 24 MiB by default. When a bound is reached, entities that have ended go first, then by kind (peer addresses and connections before processes and cgroups), then the least recently seen. Pinned entities are never evicted, and a graph full of pinned entities refuses new ones. The edge records are packed to 16 bytes. The test `a_graph_at_its_default_bounds_stays_inside_the_documented_budget` fills a graph to 19,587 entities and 98,884 edges and measures about 19.6 MiB, and the size model in the code understates the measurement by about 1.18 times, which the budget leaves room for.
- **Peers.** The remote address of a connection is stored as a keyed hash by default, with a salt that exists only in the memory of the agent, so that two sockets that talk to the same peer match without the graph holding the address. `peer_addresses = "clear"` stores them.

## Incident flow

Conceptual from step 3 on. The default agent implements steps 1 and 2 and writes the incident as a record. The Hub stores it behind a feature, `sysora reason` reads its case file, and the policy engine and the executor exist as libraries that nothing in the agent calls. The orchestrator does not exist.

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

Illustrative. The LLM receives a compact summary, not raw telemetry:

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

The transport, identity, resilience, store, producer, reader and outbound parts below are implemented and described in [the Hub](hub.md). Correlation, reuse and the LLM options are Conceptual.

- **Transport:** a framed Protobuf-wire protocol over mutual TLS 1.3, outbound from the agent ([ADR 0040](adr/0040-hub-wire-protocol.md)). gRPC was measured and not chosen.
- **Identity:** per-host certificates from the Hub's own CA, one-time enrollment, revocation, renewal and tenant isolation ([ADR 0041](adr/0041-hub-credentials-and-enrollment.md)).
- **Resilience:** a bounded on-disk spool, idempotent retries with deduplication on `(host, boot_id, seq)`, bounded queues. Batches are not compressed.
- **Store:** SQLite, a tenant in every key, retention and quotas ([ADR 0042](adr/0042-hub-store.md)).
- **Producers:** an agent can also send its status snapshot and the case files of finished investigations, through an optional `Outbound` hook that adds no thread and no memory when it is off ([ADR 0063](adr/0063-the-agent-sends-status-and-case-files-through-an-outbound-hook.md)).
- **Readers:** a local Unix-socket API for the administrator and a second listener, off by default, where an operator with a client certificate reads one tenant ([ADR 0065](adr/0065-operators-read-the-hub-over-a-second-listener.md)).
- **Outbound, optional:** notifications (webhook, Slack, Teams, PagerDuty) and OpenTelemetry export, in the crates `sysora-notify` and `sysora-otel`, linked into the Hub only with the `notify` and `otel` features, on the HTTP client of the model providers ([ADR 0064](adr/0064-notifications-and-opentelemetry-export-are-optional-hub-features.md)). The agent never depends on them.
- **Correlation:** windows, deploys and cross-machine dependencies; group alerts with the same cause.
- **Reuse:** consult similar past investigations without assuming the cause is identical.
- **LLM options:** a local central endpoint (llama.cpp), an endpoint you run, an explicitly configured external API, or no LLM. The Reasoner is configured on the Hub only; agents never contact it ([ADR 0006](adr/0006-ship-small-models-with-the-install.md)).

## Scaling

Conceptual, because it depends on a Hub that was not measured with many agents. Example: 20 Ubuntu servers, each with one Rust daemon containing compact micro-agents, and one Hub. A single shared LLM serves **incidents**, not the raw flow.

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

The table above is the design. What the v0.1 agent does today:

| Failure | Behavior |
|---|---|
| A collector fails | The other collectors run. The failing one backs off, and `agent.collector_errors` counts it. |
| A data source is missing or cannot be read | If the collector has never worked, it is `unavailable` and is not counted as an error. If it worked before, it is `degraded`. |
| An observer panics | The panic is caught. After three in a row the observer is disabled and its findings are cleared. |
| A model is missing, tampered with, unsupported or over budget | The model is rejected and counted in `agent.models_rejected`. The agent keeps running. |
| A sink fails | The records of that round are dropped for that sink and counted in `agent.sink_errors_total`. Delivery is retried in the next round. |
| A sink is slow | Its queue fills and then drops records by the configured policy, counted in `agent.sink_dropped_total`. The round does not wait for it beyond `flow.settle`. |
| The agent exceeds its own budget | The governor widens cadences and pauses sources by cost class, says so in a finding, and returns when the agent is calm again. At the hard cap in the Safe level it can stop the agent. |
| A reload is rejected | The agent keeps the last good configuration, counts the failure and raises the finding `agent.reload_failed`. |
| The store reaches `store.max_series` | New series are rejected and counted in `agent.samples_rejected_total`. |
| A round takes longer than the interval | A warning is logged and the missed rounds are skipped. |
| The agent crashes or is stopped | Applications are unaffected. The agent only reads, and nothing depends on it. systemd restarts it on failure, and Kubernetes restarts the container when its liveness probe fails. |
| The loop hangs | Not isolated. The status file stops updating and `sysora health` fails. |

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

In v0.1 the agent is a synchronous loop, so Tokio is not a dependency yet. It uses clap, clap_complete, serde, TOML, tracing, thiserror, sha2, safetensors, signal-hook and rustix. Inference is a small multilayer perceptron written in Rust, and not ONNX Runtime, tract or Candle: see [ADR 0007](adr/0007-models-and-detectors-as-observers.md) and [The model pack](observers.md#the-model-pack). Aya, tonic and prost, rustls, Arrow, Parquet, SQLite, llama.cpp and Wasmtime are not used.

Dependencies and footprint must be evaluated before being fixed. A tensor runtime must not be reimplemented from scratch without a research hypothesis.

No Kafka or Flink in the MVP: SQLite or a local spool plus gRPC are sufficient initially. ClickHouse, Arrow/Parquet, Kafka/Redpanda/Flink and object storage are optional for large scale.

## Repository layout

What exists today:

```text
sysora/
  Cargo.toml
  crates/
    telemetry/ event-engine/ host/ cloud/ collectors/
    models/ observers/ agent/ prompt/ cli/
  ml/
  models/
    sysora-trained/
  deploy/
    config/ kubernetes/ systemd/
  packages/
    npm/
  scripts/
  docs/
  .github/workflows/
  Dockerfile
  Makefile
```

| Path | Contents |
|---|---|
| `crates/telemetry` | Samples, metrics, labels, series keys and timestamps. |
| `crates/event-engine` | The bounded series store, windows and trends. |
| `crates/host` | `HostPaths`, so the agent can observe a node from a container. |
| `crates/cloud` | Offline detection of provider, orchestrator, container runtime and virtualization. |
| `crates/collectors` | The 13 collectors and the metric catalog. |
| `crates/models` | The model pack format, the integrity checks and the inference. |
| `crates/observers` | The `Observer` trait, the pipeline, the detectors, the model observer, hysteresis, incidents and the default rules. |
| `crates/agent` | The loop, the configuration, the sinks and the status file. |
| `crates/prompt` | Terminal prompts, a spinner and a virtual screen for tests. |
| `crates/cli` | The `sysora` binary. |
| `ml/` | Python tooling that builds and verifies model packs, evaluates detectors on recorded runs and trains small perceptrons. |
| `models/` | The model pack `sysora-trained`, its card and its `NOTICE`. |
| `deploy/` | The systemd unit, the example configurations and the Kubernetes manifests. |
| `packages/npm` | The npm launcher, the scripts that stage and publish the npm packages, and their tests. |
| `crates/lab` | The Lab and Bench runner, `sysora-lab`. |
| `bench/` | The benchmark definition: environments, workloads, faults, campaigns and baselines. |
| `scripts/` | The first Lab scripts, which inject four faults and record runs, and the scripts that measure the footprint and cross-check the agent. |

Still proposed, and not created:

```text
sysora/
  crates/
    ebpf/ nano/ inference/ adaptive-sampling/ protocol/ gateway/
    hub/ correlation/ context-builder/ llm-orchestrator/
    policy-engine/ remediation/ security/ sdk/
  packages/
    npm-sdk/
  ml/
    datasets/ preprocessing/ predictor/ nano/ reasoner/
    verifier/ fine-tuning/ quantization/ evaluation/
  lab/
  benchmarks/
  tests/
```

Models and inference are in `crates/models` and `crates/observers` today, so whether `nano/` and `inference/` become separate crates is open. The Lab runner is `crates/lab`, and the first Lab scripts remain in `scripts/`. The rest of this list is a proposal.
