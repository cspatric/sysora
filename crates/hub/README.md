# sysora-hub

The central Hub. Agents dial in over mutual TLS (`sysora-transport`), send batches of records (`sysora-protocol`) and the Hub keeps them in an embedded SQLite store, separated by tenant.

## Run it

```console
$ sysora hub start --hub-config /etc/sysora-hub/hub.toml
```

See `docs/hub.md` for configuration, enrollment, revocation and operations.

The decisions are [ADR 0041](../../docs/adr/0041-hub-credentials-and-enrollment.md) for credentials and [ADR 0042](../../docs/adr/0042-hub-store.md) for the store.
