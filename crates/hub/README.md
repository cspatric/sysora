# sysora-hub

The central Hub. Agents dial in over mutual TLS (`sysora-transport`), send batches of records (`sysora-protocol`) and the Hub keeps them in an embedded SQLite store, separated by tenant. The records are findings, incident states, the last status snapshot of each host and case files.

## Run it

```console
$ sysora hub start --hub-config /etc/sysora-hub/hub.toml
```

See `docs/hub.md` for configuration, enrollment, revocation and operations.

## Readers

- A local API on a Unix socket for the administrator: fleet, incidents, case files, the last status of a host, enrollment and revocation.
- An optional second listener, off until `operator_listen` is set, where an operator with a client certificate of the operator role reads one tenant over mutual TLS. It serves six read-only routes, one request per connection, with hard bounds.

## Optional outbound features

Both are off by default and absent from a build that does not ask for them. A table in `hub.toml` for a feature the build lacks is refused at start.

| Feature | Crate | What it does |
|---|---|---|
| `notify` | `sysora-notify` | Announces incidents through webhook, Slack, Teams and `PagerDuty` channels |
| `otel` | `sysora-otel` | Exports findings, incidents and status gauges to an OTLP/HTTP collector as JSON |

The agent depends on neither.

The decisions are [ADR 0041](../../docs/adr/0041-hub-credentials-and-enrollment.md) for credentials, [ADR 0042](../../docs/adr/0042-hub-store.md) for the store, [ADR 0064](../../docs/adr/0064-notifications-and-opentelemetry-export-are-optional-hub-features.md) for notifications and OpenTelemetry and [ADR 0065](../../docs/adr/0065-operators-read-the-hub-over-a-second-listener.md) for operators.
