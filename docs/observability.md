# Observability

Sysora must observe hosts **without depending on OpenTelemetry** and without requiring application changes. OpenTelemetry/OTLP is supported as an optional enrichment.

## Data sources

| Source | Signals |
|---|---|
| eBPF (Aya) | Selected events for processes, network, disk, scheduling and latencies |
| `/proc`, `/sys`, cgroups v2, PSI | CPU, RSS, memory, pressure, I/O, limits and OOM |
| journald, log files | Errors, restarts and application messages |
| systemd | Service states and events |
| Docker/containerd, Kubernetes (optional) | Metadata, lifecycle, resources and events |
| Git, deployment metadata, Tree-sitter | Commits, diffs, code structure, versions |
| HTTP health checks, native metrics | Availability, latency, service-specific signals |
| OTLP/OpenTelemetry, optional SDKs | Traces, exceptions, spans and business context |

All of these sources are read by Sysora's own collectors. **No exporter, collector sidecar, Prometheus or Grafana is needed**; see [Self-contained by design](architecture.md#self-contained-by-design).

```mermaid
flowchart LR
  INIT["Agent init"] --> CAP{"eBPF supported<br/>and permitted?"}
  CAP -- yes --> EB["Enable selected eBPF probes"]
  CAP -- no --> FB["Fallback: procfs, cgroups v2, PSI, journald"]
  EB --> CORE["Common pipeline"]
  FB --> CORE
  OTLP["OTLP / SDK input<br/>(optional)"] -. enrich .-> CORE
```

## Limits of what can be seen

- There is **no total visibility** into business rules without instrumentation or integration.
- eBPF does not replace semantic traces, must not indiscriminately capture payloads, and has kernel and permission requirements.
- The agent must **detect capabilities at init** and fall back to procfs/journald when eBPF is unavailable.
- Secrets, request bodies and sensitive content are **not collected by default**.
- Every event identifies PID, cgroup, host, service, deployment and timestamp. The pipeline must cope with **PID reuse** and **divergent clocks**.

## Event Intelligence Engine

Rust pipeline:

```mermaid
flowchart LR
  A["Async collection"] --> B["Normalization"]
  B --> C["Redaction"]
  C --> D["Window aggregation"]
  D --> E["Log fingerprints<br/>and dedup"]
  E --> F["Features"]
  F --> G["Anomaly detection"]
  G --> H["Local correlation"]
  H --> I["Evidence package"]
```

- **Techniques:** approximate histograms/quantiles, rates, derivatives, EWMA, MAD, change-point detection and compact models.
- **History:** a bounded circular buffer (for example 15 minutes) plus references to evidence.
- **Priority:** important events get priority; data loss is counted.

## Adaptive observability

Collection intensity follows the host's state:

| State | Behavior |
|---|---|
| `NORMAL` | Low sampling; metrics every 10 s as a starting point |
| `SUSPECT` | Increase targeted collection |
| `INVESTIGATE` | Specific traces/diagnostics under a budget |
| `CRITICAL` | Engage the Hub and LLM |
| `RECOVERY` | Verify, then reduce collection with hysteresis |

The states and their meaning come from the specification. The transitions below are **illustrative** and must be defined and tested during v0.4.

```mermaid
stateDiagram-v2
  [*] --> NORMAL
  NORMAL --> SUSPECT: weak anomaly signal
  SUSPECT --> NORMAL: signal clears
  SUSPECT --> INVESTIGATE: anomaly confirmed
  INVESTIGATE --> CRITICAL: incident declared
  INVESTIGATE --> RECOVERY: signal gone
  CRITICAL --> RECOVERY: action verified or incident closed
  RECOVERY --> NORMAL: stable for the hysteresis period
  RECOVERY --> SUSPECT: signal returns
```

Rules that always apply:

- Hard cost ceilings exist in **every** state.
- Never instrument more if doing so would worsen host pressure.

## Worked volume example (hypothetical)

- 20 hosts × 100 events/s = **172.8 million events/day**.
- At 200 bytes/event ≈ **34.56 GB/day** before aggregation.
- Two incidents per host per day ⇒ 40 investigations before deduplication, each possibly with several calls.

Conclusion: an LLM must never process this volume continuously. It sees incidents, not the stream.

## Performance and isolation

- Tokio, bounded channels, ring buffers and batching.
- Internal backpressure that **never propagates blocking to applications**.
- Adaptive sampling, priorities, TTLs, deduplication, circuit breakers and jitter.
- Bounded disk spool.
- cgroups / systemd `CPUQuota` / `MemoryMax` and a thread limit for the agent.
- Do not trace every syscall continuously; keep aggregations in the kernel where appropriate.
- Bound label cardinality.
- Watchdog, graceful shutdown and a health check for the agent itself.

## Initial targets (to validate, not guarantees)

- Agent without optional host-side models ≤ 100 MB RSS.
- Host-side models: up to a further 100 MB of resident memory combined (a ceiling, not a target; see [ADR 0004](adr/0004-host-model-memory-budget.md)). Worst case is therefore about 200 MB, roughly 5% of a 4 GB host.
- ≤ 1% of one core on average under normal load.
- Application p95 increase < 1%.
- Metrics every 10 s; 15-minute ring buffer within a memory budget.
- 20 hosts sharing one Hub.

Validation plan: benchmark on a 4 GB host running a PHP workload, with and without the agent; test saturation, disconnection, full queues, event loss, concurrency and incident storms. Limits should be adapted to the hardware.
