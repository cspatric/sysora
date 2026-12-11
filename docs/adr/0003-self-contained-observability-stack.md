# 0003. Self-contained observability stack

- **Status:** Accepted
- **Date:** 2026-12-11
- **Deciders:** Project owner

## Context

Most infrastructure monitoring assumes an external stack: node_exporter or an OpenTelemetry Collector for collection, Prometheus or Loki for storage, Grafana for dashboards and alerts, and often Kafka for transport. Requiring that stack would contradict Sysora's goals: it must install and produce value on a single Ubuntu host with 4 GB of RAM, work local-first and cloud-independent, and never force users to instrument their applications.

The specification already states that OpenTelemetry is an optional integration, never a prerequisite. The project owner additionally requires that Sysora not depend on Grafana.

## Decision

Sysora will be **self-contained**. No component in the default install or runtime path may require Grafana, Prometheus, an OpenTelemetry Collector, Loki, Tempo, Elasticsearch, Kafka or any cloud service.

Concretely:

- The agent collects signals directly from the kernel and system services (procfs, sysfs, cgroups v2, PSI, journald, systemd, and eBPF when available).
- Transport is Sysora's own gRPC/Protobuf protocol over mTLS, with a bounded on-disk spool.
- Storage is embedded: an in-memory ring buffer and bounded spool on hosts; an embedded store (SQLite and Parquet) in the Hub.
- Visualization and alerting are provided by the Sysora Console (served by the Hub) and the CLI.
- Optional integrations (OTLP ingest, SDKs, webhooks, ClickHouse and similar at large scale) may exist, but each must be opt-in, must have no effect on the default path, and must not be required for any core feature.

## Alternatives considered

- **Build on Prometheus and Grafana** — mature and familiar, but makes two external services mandatory and ties the data model to a metrics-only view.
- **Build on an OpenTelemetry Collector pipeline** — vendor-neutral, but requires application instrumentation to be useful for application-level insight and adds a mandatory component.
- **Optional compatibility exporters in the MVP** — not rejected in principle, but deferred; they add scope without helping the first milestones.

## Consequences

- **Positive:** a single install produces value; a smaller attack surface and footprint; full control of the data model, including evidence and incident structure.
- **Negative:** Sysora must build its own minimal Console, storage layout and alerting, which is more work than reusing existing tools, and users lose the Grafana ecosystem of ready-made dashboards unless an optional integration is added later.
- **Follow-ups:** validate that the embedded Hub store is sufficient at the target scale (about 20 hosts) by measurement; decide the Console technology and the read API shape; define which optional integrations are worth supporting after v0.4.
