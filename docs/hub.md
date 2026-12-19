# The Hub

The Hub is a separate process that receives findings, incident states, status snapshots and case files from many hosts, keeps them per tenant, and answers questions about the fleet. It is built into the `sysora` binary as `sysora hub start` when the `hub` cargo feature is on, and the agent side is built in when the `uplink` feature is on. A default build has neither and behaves as before: no thread, no socket and no extra dependency.

The decisions are in [ADR 0040](adr/0040-hub-wire-protocol.md) (wire protocol), [ADR 0041](adr/0041-hub-credentials-and-enrollment.md) (credentials) and [ADR 0042](adr/0042-hub-store.md) (store). The threat analysis is in [security](security.md#the-hub) and the deployment in [deployment](deployment.md#the-hub).

## What exists and what does not

| Built and tested | Not built |
| --- | --- |
| Framed protocol over mutual TLS 1.3, bounded on both ends | gRPC (rejected in ADR 0040), compression, more than one batch in flight |
| One-time token enrollment, proof of possession, pinned CA | External CA import, hardware key storage |
| Revocation at the handshake and in live sessions, renewal over the session | Operator roles in certificates |
| Agent spool and store-and-forward, bounded, restart safe | Spool encryption, fsync of every write |
| SQLite store, per-tenant isolation, dedup, retention, quotas, rate limit | Horizontal scaling, a store other than SQLite |
| Read API on a Unix socket with a peer uid check | Read API over TCP with TLS client authentication (`api_listen = "tcp:…"` is refused at startup) |
| `sysora hub` commands, agent `[hub]` section, `agent.hub.*` series | Notifications (webhook, Slack, PagerDuty, email), the OpenTelemetry sink |
| Hub stores finding, incident, status and case file records | The agent emitting status snapshots and case files: it sends findings and incidents; the Hub accepts the other two kinds, but no agent code produces them yet |

Email notifications are not planned: sending mail safely needs an SMTP client with TLS and authentication, and no small audited crate was chosen. A webhook covers the same need.

## How a host reaches the Hub

```text
agent ──(1) enroll with a one-time token──▶ Hub          ALPN sysora-enroll/1, server authentication
agent ◀─(2) certificate for its own key──── Hub
agent ──(3) Hello, then batches────────────▶ Hub         ALPN sysora-hub/1, mutual TLS 1.3
agent ◀─(4) Ack: accepted, deferred or rejected
```

The agent always dials out. It never opens a listening port, and the protocol has no message with which the Hub could ask the agent to do anything.

### Enrollment

On the Hub host:

```console
$ sysora hub enroll --tenant acme --name node-1
sysora1.4b1c….9e07…
Valid until 2026-12-18 14:00:00Z, usable once.
```

On the host to enroll, as the user that runs the agent:

```console
$ sysora hub join --token sysora1.4b1c….9e07… --address hub.example.com:7443
Enrolled as host h-3f2a… in tenant acme.
Identity written to /var/lib/sysora/hub/identity.pem (mode 0600).
```

Then set `[hub] enabled = true`, `address` and, when the certificate name differs from the host in the address, `server_name`, and restart the agent. A token expires after `token_ttl` (1 hour by default), works once, and five failed attempts from one address in a minute lock that address out for the rest of the minute. The agent refuses to read an identity file that is not `0600`.

### Revocation and renewal

```console
$ sysora hub revoke --tenant acme --host h-3f2a…
```

The credential of the host stops working at the next handshake, and a session that is open ends within a second with `Revoked`. The agent then reports the link as refused, stops retrying fast, and keeps its spool. Revoking a host that does not exist in the tenant answers 404.

A credential lives `credential_lifetime` (90 days by default). When the agent has passed the `renew_after` time of its identity, or the Hub recommends it, the agent asks for a new certificate over the session it already has. The old one stays valid for `renewal_grace` (24 hours) in case the response is lost.

### What leaves the host

`[hub] redaction = "strict"` is the default. Before a record is queued, the `summary` text of findings and incident members is removed, and every label value that is not a short identifier (up to 64 characters from `A-Za-z0-9._:/@-`) is replaced by `h:` and 16 hexadecimal characters of its SHA-256. That is a pseudonym, not encryption: a value that can be guessed can be tested against it. `redaction = "none"` sends records as they are and must be chosen on purpose.

## The agent side

The `[hub]` section is documented in [configuration](configuration.md#hub). The uplink is one thread named `sysora-uplink` and a bounded in-memory queue. It is a sink from the agent's point of view and never blocks a round: when the queue is full the oldest record is dropped and counted.

| Bound | Value |
| --- | --- |
| In-memory queue | `queue_max_records` (1,024) and 4 MiB |
| Spool on disk | `spool_max_mb` (32) and `spool_max_records` (100,000), whichever is reached first |
| Spool segment | one eighth of `spool_max_mb`, between 128 KiB and 1 MiB |
| Batch | `batch_max_records` (256), 1 MiB frame, 64 KiB record |
| Threads | 1, no listening socket |
| Reconnect backoff | `backoff_min` to `backoff_max`, with jitter between half and all of the current ceiling |

When the Hub cannot be reached, records go to the spool. When the spool is full the **oldest whole segment is dropped first**, so the newest records survive. The loss is counted in `dropped_records` and `dropped_bytes`, stored in the spool state file, reported to the Hub in the next Hello, and exposed by the series below. Because segments are dropped whole, up to a quarter of the capacity can be lost at once. The spool does not call `fsync` after each write: a power loss can lose the unsynced tail, while a crash of the agent process loses nothing. A damaged frame is cut off, together with what follows it in its segment, and counted in `corrupt_records`.

If the Hub holds a write while the agent shuts down, the records still in the queue can be lost; shutdown waits at most three seconds.

### Series

The `agent.hub.*` series are emitted by the `HubVitals` observer only when the uplink is on. They are not rows of the [observability](observability.md) catalog, which lists the series of every build.

| Series | Kind | Unit | Meaning |
| --- | --- | --- | --- |
| `agent.hub.connected` | gauge | count | 1 while a session is up |
| `agent.hub.spool_pending_records` | gauge | count | Records waiting for an acknowledgement |
| `agent.hub.spool_pending_bytes` | gauge | bytes | Their size on disk |
| `agent.hub.spool_oldest_pending_seconds` | gauge | seconds | Age of the oldest one, 0 when none |
| `agent.hub.clock_skew_seconds` | gauge | seconds | Agent clock minus Hub clock, from the last Welcome |
| `agent.hub.dropped_records_total` | counter | count | Records lost to a full queue or spool |
| `agent.hub.dropped_bytes_total` | counter | bytes | Their size |
| `agent.hub.rejected_records_total` | counter | count | Records the Hub refused, for example over quota |
| `agent.hub.records_acked_total` | counter | count | Records the Hub acknowledged |
| `agent.hub.reconnects_total` | counter | count | Connections made after the first |

The status file carries the uplink state in the `detail` of the Hub sink: starting, not enrolled (no identity file), connecting, connected, backoff, refused (revoked, expired, invalid token, unsupported protocol version, or a TLS alert) or stopped, with the spool counters.

## The Hub side

`hub.toml` is strict: an unknown key is an error. Every key has a default, and `deploy/hub/hub.toml` is an example.

| Key | Default | Meaning |
| --- | --- | --- |
| `data_dir` | `/var/lib/sysora-hub` | The store, the CA and the credential directory |
| `listen` | `0.0.0.0:7443` | Where agents connect |
| `server_names` | `["localhost"]` | The names the server certificate is valid for |
| `api_listen` | `unix:/run/sysora-hub/api.sock` | The read API, a Unix socket only |
| `enrollment` | `true` | Whether new hosts may enroll |
| `max_connections` | 256 | Concurrent sessions, one thread each |
| `io_timeout` | `30s` | Per read or write |
| `token_ttl` | `1h` | Life of an enrollment token |
| `credential_lifetime` | `2160h` | Life of a host certificate (90 days) |
| `renewal_grace` | `24h` | How long a replaced certificate keeps working |
| `retention_days` | 30 | Records older than this are deleted |
| `records_per_minute` | 6000 | Per host; over it the Hub answers Deferred |
| `max_hosts_per_tenant` | 1000 | Enrollment limit |
| `max_tenant_mb` | 1024 | Per-tenant store quota; over it records are Rejected |

`<data_dir>/pki` is `0700` and `ca.key` is `0600`, and the Hub refuses to start otherwise.

### The read API

The API listens on a Unix socket with mode `0600` in a `0700` directory, and the Hub checks the uid of each peer against its own. Anyone who can use the socket can read every tenant and enroll or revoke hosts, so access to the socket is the operator's privilege. The `sysora hub` client commands use it.

| Route | Returns |
| --- | --- |
| `GET /v1/status` | Version, uptime, connected hosts, tenant count, CA pin |
| `GET /v1/pin` | The CA pin |
| `GET /v1/tenants` | Tenant names |
| `GET /v1/hosts?tenant=` | Hosts with last seen time, connection, credential state, open incidents, spool report, clock skew |
| `GET /v1/incidents?tenant=&open=&host=&limit=` | Incidents, newest first, 1,000 at most |
| `GET /v1/cases?tenant=&host=&id=` | A case file |
| `POST /v1/enroll` `{tenant, name}` | A token and its expiry |
| `POST /v1/revoke` `{tenant, host_id}` | The number of credentials revoked |

The `tenant` parameter is required; leaving it out is a 400. A request is parsed with a head of at most 16 KiB and a body of at most 8 KiB, and only `GET` and `POST` are accepted.

An incident that belongs to an earlier boot of a host and was never resolved shows the state `unresolved_at_restart`. The Hub does not decide that it ended.

## Verification

The integration tests run a real Hub, a real uplink and real TLS over loopback. They are hermetic.

| Area | What is checked |
| --- | --- |
| Delivery | Enrollment, delivery, fleet view and incident resolution end to end; a resent batch is stored once |
| Isolation | Two tenants with the same host names and incident ids never see each other's rows or case files, at the store and through the API |
| Revocation | A revoked host loses its live session, cannot reconnect, and its records are not stored while its spool keeps them; a revoked certificate is refused at the handshake |
| Enrollment | A token works once; a forged or expired token fails; the failed-enrollment limit holds |
| Limits | A tenant over quota gets rejections; the Hub keeps its pin and credentials across a restart |
| Time and restarts | A new boot id leaves the old incident `unresolved_at_restart`; a skewed clock is reported |
| Renewal | A credential with a 6 s lifetime renews and the new certificate works |
| Partition | A partition and its healing (60 records spooled, 80 delivered, none dropped); a link cut repeatedly (300 records stored exactly once); message loss, duplication and holding of acknowledgements and batches (60 delivered once); a spool overflow during a partition (survivors in order, the newest included, the loss reported to the Hub) |

The tests are in `crates/protocol`, `crates/transport`, `crates/spool`, `crates/uplink`, `crates/hub` and `crates/cli/tests/hub.rs`. The CLI test needs `--features hub` to exercise the commands; without the feature it checks that the commands name the missing feature.

## What was not measured

- Throughput and memory of the Hub with many concurrent agents. The store was measured alone ([ADR 0042](adr/0042-hub-store.md)), the Hub as a whole was not.
- The cost of the agent uplink on a host over time. The binary growth of the features is in [distribution](distribution.md#features).
- Behaviour over a real wide-area network; the partition tests use loopback and a fault proxy.
