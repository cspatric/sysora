# sysora-hub

The central Hub. Agents dial in over mutual TLS (`sysora-transport`), send batches of records (`sysora-protocol`) and the Hub keeps them in an embedded SQLite store, separated by tenant.

## Run it

```console
$ sysora hub start --config /etc/sysora-hub/hub.toml
```

See `docs/hub.md` for configuration, enrollment, revocation and operations.
