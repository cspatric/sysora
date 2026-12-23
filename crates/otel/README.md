# sysora-otel

OpenTelemetry export for the Sysora Hub. The Hub links the crate only when it is built with the `otel` feature, and the agent never depends on it, so a base build has no OpenTelemetry code and no extra dependency. A Hub built without the feature refuses an `[otel]` table in its configuration instead of ignoring it.

## What is exported

The exporter speaks OTLP over HTTP with the JSON encoding to `<endpoint>/v1/logs` and `<endpoint>/v1/metrics`.

| Signal | Source | Content |
| --- | --- | --- |
| log record, `event.name` `sysora.finding` | every accepted finding record | the summary as the body, severity mapped to the OTLP numbers (info 9, warning 13, critical 17), attributes for the tenant, the host, the observer, the rule, the domain and the phase |
| log record, `event.name` `sysora.incident` | every accepted incident record | the summaries of the active findings as the body, attributes for the tenant, the host, the incident id, the domain, the severity, the peak severity, the change (`opened`, `updated`, `resolved`) and the open and resolution times |
| gauge `sysora.agent.up`, `sysora.agent.ticks`, `sysora.agent.incidents.open`, `sysora.agent.governor` | every accepted status record | the values of the status summary the Hub keeps, with the tenant and the host as attributes; the governor level is the `level` attribute of a gauge fixed at 1 |

The resource carries `service.name` (default `sysora-hub`), `service.version` and the attributes of the `resource` table. The scope is `sysora`.

The series that a host collects (CPU, memory, disks) never leave the host: the agent sends findings, incidents, its status snapshot and case files to the Hub, and only those can be exported. An agent-side OTLP sink is not built.

## Configuration

```toml
[otel]
endpoint = "https://collector.example.com:4318"
allow = ["collector.example.com"]
token_ref = "credential:otlp-token"
resource = { "deployment.environment" = "prod" }
```

| Key | Default | Limit |
| --- | --- | --- |
| `endpoint` | required | `https://`, or `http://` to this machine only, at most 2048 bytes, no user name, query or fragment; a base path is kept |
| `allow` | required | 1 to 32 egress rules; the endpoint must match one, and this machine is always allowed |
| `token_ref` | none | a secret reference, sent as a bearer token, or as the value of `token_header` |
| `token_header` | none | a lower case header name, needs `token_ref` |
| `service_name` | `sysora-hub` | 1 to 64 letters, digits, dots, dashes, underscores |
| `resource` | none | at most 16 attributes, lower case dotted keys, values of 1 to 128 characters, never `service.name` |
| `queue` | 2048 | 1 to 100000 items; when it is full the oldest item is dropped and counted |
| `batch` | 200 | 1 to 1000 items per request, and not above `queue` |
| `flush_interval` | `5s` | 500ms to 60s |
| `timeout` | `10s` | 1s to 60s for the whole request, reply included |
| `retries` | 3 | 0 to 5 more attempts for a connection failure, a timeout, a 429 and a 5xx, with backoff doubling from `retry_backoff` (10ms to 30s, capped at 60s) and `Retry-After` honoured up to 60 seconds |
| `signals` | all three | a list of `findings`, `incidents` and `metrics`, each at most once |
| `dry_run` | `false` | renders and counts, sends nothing |

Unknown keys and literal secrets are refused. Text values are redacted and cut at 2048 characters before they are encoded. Identifiers are only reduced to a safe alphabet. A redirect is never followed, a reply is read up to 64 KiB, and an OTLP `partialSuccess` is counted as `rejected` with its message.

## Why JSON and not Protobuf

The measurement is in ADR 0064. In short, the Hub already links `serde_json`, so the JSON encoding adds no crate, while the Protobuf encoding adds at least six crates with hand written messages and about forty with the official types. JSON is about 2.7 times larger on the wire for the same records. A collector that accepts only `application/x-protobuf` cannot receive these exports.

## Not covered

- The exporter was tested against local mock collectors over loopback HTTP, which check the field names and encodings of the OTLP JSON mapping. A real collector and real HTTPS delivery are **Verify**: no collector was available and the HTTP client trusts the public web roots only.
- There are no traces, no histograms and no sums.
