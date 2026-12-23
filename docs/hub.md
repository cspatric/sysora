# The Hub

The Hub is a separate process that receives findings, incident states, status snapshots and case files from many hosts, keeps them per tenant, and answers questions about the fleet. It is built into the `sysora` binary as `sysora hub start` when the `hub` cargo feature is on, and the agent side is built in when the `uplink` feature is on. Two more features add optional outbound paths to the Hub: `notify` (webhook, Slack, Teams and PagerDuty notifications) and `otel` (OpenTelemetry export). A default build has none of them and behaves as before: no thread, no socket and no extra dependency.

The decisions are in [ADR 0040](adr/0040-hub-wire-protocol.md) (wire protocol), [ADR 0041](adr/0041-hub-credentials-and-enrollment.md) (credentials), [ADR 0042](adr/0042-hub-store.md) (store), [ADR 0063](adr/0063-the-agent-sends-status-and-case-files-through-an-outbound-hook.md) (status and case files), [ADR 0064](adr/0064-notifications-and-opentelemetry-export-are-optional-hub-features.md) (notifications and OpenTelemetry) and [ADR 0065](adr/0065-operators-read-the-hub-over-a-second-listener.md) (operators). The threat analysis is in [security](security.md#the-hub) and the deployment in [deployment](deployment.md#the-hub).

## What exists and what does not

| Built and tested | Not built |
| --- | --- |
| Framed protocol over mutual TLS 1.3, bounded on both ends | gRPC (rejected in ADR 0040), compression, more than one batch in flight |
| One-time token enrollment, proof of possession, pinned CA | External CA import, hardware key storage |
| Revocation at the handshake and in live sessions, renewal over the session | Renewal of operator credentials: an operator enrolls again |
| Agent spool and store-and-forward, bounded, restart safe | Spool encryption, fsync of every write |
| SQLite store, per-tenant isolation, dedup, retention, quotas, rate limit | Horizontal scaling, a store other than SQLite |
| Read API on a Unix socket with a peer uid check | The same API on the network: `api_listen = "tcp:…"` is refused at startup |
| [Operator listener](#operators-over-the-network): read-only, mutual TLS, one tenant per credential | A write API on the network, a credential that spans tenants, operator roles finer than "reads its tenant" |
| [Agent producers](#status-and-case-files): status snapshots and case files, off by default, behind the egress policy | Snapshots for the time of an outage: none are produced while the link is down, by design |
| [Notifications](#notifications) through webhook, Slack, Teams and PagerDuty, Hub feature `notify` | Email, Teams "Workflows" URLs with a query string, a notification state that survives a restart, proof of delivery to the real services (**Verify**) |
| [OpenTelemetry export](#opentelemetry-export) of findings, incidents and status gauges over OTLP/HTTP with JSON, Hub feature `otel` | An OTLP sink in the agent, host series on the Hub, traces, Protobuf, gRPC, proof of delivery to a real collector (**Verify**) |
| `sysora hub` commands, agent `[hub]` section, `agent.hub.*` series | A Hub authority for the executor, see [below](#executor-authority) |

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

Status snapshots and case files carry more host detail than a finding does, so they are off by default and have their own gate: the agent refuses to start with `send_status` or `send_cases` when the `[privacy]` egress policy does not allow the Hub address. An address on the local machine is always allowed. Any other needs an entry in `privacy.allowed_destinations` or `privacy.external_upload = true`. Findings and incidents are not gated this way, so a configuration that was valid before stays valid.

## The agent side

The `[hub]` section is documented in [configuration](configuration.md#hub). The uplink is one thread named `sysora-uplink` and a bounded in-memory queue. It is a sink from the agent's point of view, so the agent also gives it the delivery thread that every sink has, named `sysora-sink-N`. It never blocks a round: when the queue is full the oldest record is dropped and counted.

| Bound | Value |
| --- | --- |
| In-memory queue | `queue_max_records` (1,024) and 4 MiB |
| Spool on disk | `spool_max_mb` (32) and `spool_max_records` (100,000), whichever is reached first |
| Spool segment | one eighth of `spool_max_mb`, between 128 KiB and 1 MiB |
| Batch | `batch_max_records` (256), 1 MiB frame, 64 KiB record |
| Threads | `sysora-uplink` and the sink delivery thread, no listening socket |
| Reconnect backoff | `backoff_min` to `backoff_max`, with jitter between half and all of the current ceiling |

When the Hub cannot be reached, records go to the spool. When the spool is full the **oldest whole segment is dropped first**, so the newest records survive. The loss is counted in `dropped_records` and `dropped_bytes`, stored in the spool state file, reported to the Hub in the next Hello, and exposed by the series below. Because segments are dropped whole, up to a quarter of the capacity can be lost at once. The spool does not call `fsync` after each write: a power loss can lose the unsynced tail, while a crash of the agent process loses nothing. A damaged frame is cut off, together with what follows it in its segment, and counted in `corrupt_records`.

If the Hub holds a write while the agent shuts down, the records still in the queue can be lost; shutdown waits at most three seconds.

### Status and case files

Two producers are built into the uplink, both off by default and both optional in the build: without the `uplink` feature the agent does not contain them, and with it they do nothing until `send_status` or `send_cases` is set. They use the `Outbound` hook of the agent, which the agent calls once per tick and which never waits for the network.

| Producer | When | What is sent | Bound |
| --- | --- | --- | --- |
| Status snapshot (`send_status`) | Every `status_period` (60 s by default, 10 s to 24 h), only while the link is up | The document of `sysora status --json`, after the uplink redaction and the text redaction of every string | The record bound of 64 KiB. The largest field that is not protected is emptied until it fits and its name goes into `omitted`. An agent with the default collectors produced 25.0 KB to 26.5 KB |
| Case file (`send_cases`) | When an investigation finishes and its file is on disk | The case file, redacted and bounded the same way | The record bound, at most 60 per minute, the excess counted |

A status is level-triggered: the Hub wants the latest one, so no snapshot is produced while the link is down, the period is skipped and counted, and the next fresh snapshot follows the reconnect. A snapshot that is already queued when the link falls shares the queue and the spool with the findings and is delivered in order. A case file is store-and-forward like a finding, in the same queue and spool. The Hub keeps the last snapshot of each host and replaces it only when the new one comes from a new boot or has a higher sequence, so a resent or reordered snapshot is a duplicate and never overwrites a newer one. A case file counts against `max_tenant_mb`, a newer copy of the same case replaces the older one, and an identical resend is a duplicate. The fleet view shows a summary (version, whether the agent is running, ticks, governor level, open incidents and any omitted fields) and `sysora hub agent-status` prints the whole document.

The fields that say whether the agent is alive are never emptied: `version`, `running`, `pid`, `started_at`, `updated_at`, `interval`, `ticks`, `last_tick`, `stopped_reason`, `governor` and `environment`. A document that still does not fit is not sent and is counted, and so is a case file that does not fit.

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
| `agent.hub.status_records_total` | counter | count | Status snapshots queued for the Hub |
| `agent.hub.case_records_total` | counter | count | Case files queued for the Hub |
| `agent.hub.producer_skipped_total` | counter | count | Status snapshots and case files not sent: no link, over the bound or over the rate limit |

The status file carries the uplink state in the `detail` of the Hub sink: starting, not enrolled (no identity file), connecting, connected, backoff, refused (revoked, expired, invalid token, unsupported protocol version, or a TLS alert) or stopped, with the spool counters.

## The Hub side

`hub.toml` is strict: an unknown key is an error. Every key has a default, and `deploy/hub/hub.toml` is an example.

| Key | Default | Meaning |
| --- | --- | --- |
| `data_dir` | `/var/lib/sysora-hub` | The store, the CA and the credential directory |
| `listen` | `0.0.0.0:7443` | Where agents connect |
| `server_names` | `["localhost"]` | The names the server certificate is valid for |
| `api_listen` | `unix:/run/sysora-hub/api.sock` | The local API, a Unix socket only |
| `operator_listen` | `""` (off) | Where operators connect over mutual TLS, for example `0.0.0.0:7444`, see [operators](#operators-over-the-network) |
| `operator_max_connections` | 16 | Concurrent operator connections, 1 to 1024 |
| `operator_max_per_address` | 4 | Concurrent operator connections from one address, at most `operator_max_connections` |
| `operator_request_timeout` | `10s` | One deadline over the handshake, the request and the reply |
| `operator_credential_lifetime` | `720h` | Life of an operator certificate (30 days), not renewed |
| `enrollment` | `true` | Whether new hosts may enroll |
| `max_connections` | 256 | Concurrent sessions, one thread each |
| `io_timeout` | `30s` | Per read or write |
| `token_ttl` | `1h` | Life of an enrollment token |
| `credential_lifetime` | `2160h` | Life of a host certificate (90 days) |
| `renewal_grace` | `24h` | How long a replaced certificate keeps working |
| `retention_days` | 30 | Records older than this are deleted |
| `records_per_minute` | 6000 | Per host; over it the Hub answers Deferred |
| `max_hosts_per_tenant` | 1000 | Enrollment limit |
| `max_tenant_mb` | 1024 | Per-tenant store quota, case files included; over it records are Rejected |
| `[notify]` | absent | Notification channels, see [configuration](configuration.md#the-hub-file) |
| `[otel]` | absent | OpenTelemetry export, see [configuration](configuration.md#the-hub-file) |

`<data_dir>/pki` is `0700` and `ca.key` is `0600`, and the Hub refuses to start otherwise.

### The local API

The API listens on a Unix socket with mode `0600` in a `0700` directory, and the Hub checks the uid of each peer against its own. Anyone who can use the socket can read every tenant and enroll or revoke hosts, so access to the socket is the operator's privilege. The `sysora hub` client commands use it.

| Route | Returns |
| --- | --- |
| `GET /v1/status` | Version, uptime, connected hosts, tenant count, CA pin |
| `GET /v1/pin` | The CA pin |
| `GET /v1/tenants` | Tenant names |
| `GET /v1/hosts?tenant=&limit=&after=&host=` | Hosts with last seen time, connection, credential state, open incidents, the summary of the last status and when it arrived, spool report, clock skew. Ordered by host id. `limit` (1 to 1,000) pages the list and the reply carries `next`, the host id to pass as `after`, or `null` on the last page. `host` selects one host. Without `limit` the whole tenant is returned, as before |
| `GET /v1/hosts/status?tenant=&host=` | The last status snapshot of a host with its boot, sequence and time, or 404 |
| `GET /v1/incidents?tenant=&open=&host=&id=&limit=&before=&since=` | Incidents, newest first, `limit` of 100 by default and 1,000 at most. The reply carries `next`, a cursor for `before`, or `null` on the last page. `id` with `host` selects one incident. Every row carries `received_ms`, when the Hub stored the last change. `since` reads the change feed, see [paging and the change feed](#paging-and-the-change-feed) |
| `GET /v1/cases?tenant=&host=&id=` | A case file |
| `GET /v1/operators?tenant=` | The operator credentials of a tenant |
| `GET /v1/notify` | The counters and the last error of every notification channel, 404 without a `[notify]` table |
| `POST /v1/notify/test` `{channel, dry_run}` | Sends a test notification through one channel, or with `dry_run` only renders it |
| `GET /v1/otel` | The counters and the last error of the OpenTelemetry export, 404 without an `[otel]` table |
| `POST /v1/otel/test` `{dry_run}` | Sends one test log record to the collector, or with `dry_run` only renders it. An empty body means `dry_run = false` |
| `POST /v1/enroll` `{tenant, name, role}` | A token and its expiry. `role` is `host` (the default) or `operator` |
| `POST /v1/revoke` `{tenant, host_id}` | The number of credentials revoked. The id of a host or of an operator |

The `tenant` parameter is required where it is shown; leaving it out is a 400. A request is parsed with a head of at most 16 KiB and a body of at most 8 KiB, and only `GET` and `POST` are accepted. A `dry_run` that is not `true` or `false` is a 400, so a mistyped flag cannot turn a rehearsal into a real delivery.

An incident that belongs to an earlier boot of a host and was never resolved shows the state `unresolved_at_restart`. The Hub does not decide that it ended.

#### Paging and the change feed

A cursor is opaque text that the Hub builds and checks: a malformed or foreign cursor is a 400, and a cursor is scoped to the tenant of the request, so it cannot read another tenant. A list of incidents is ordered by `(updated_ms, host_id, id)` newest first and is continued with `before=<next>`. A walk does not repeat or skip rows that stay unchanged while it runs, which offset paging would do. A row that is updated during the walk moves to the newest end, behind the cursor, so that walk does not see its new state: the change feed is for that.

`since` reads a change feed instead of a list. It is ordered by `(received_ms, host_id, id)` oldest first, so an incident that is updated or resolved appears again, and a record that a host delivered late after a partition, with an old timestamp, is still seen because the order is the arrival at the Hub. `since=head` returns no rows and a cursor that points at the present, and the `next` of every reply is the cursor to pass next time. The feed reports the latest state of each incident that changed, not every transition between two reads. `since` cannot be combined with `open` or `before` (400). It is a poll: the Hub does not hold a connection open. [ADR 0070](adr/0070-a-read-only-sdk-of-the-hub-read-api.md) records the decision, and [`sysora-sdk`](../crates/sdk/README.md) and [`@sysora/sdk`](../packages/sdk/README.md) are its clients.

There is no route for findings: the Hub stores them but has no index on their time, so they reach a reader only as members of incidents. The uplink does not forward shadow records, so the Hub holds none.

### Operators over the network

The local socket is for the person who administers the Hub. For a person or a dashboard on another machine the Hub has a second listener, off until `operator_listen` is set. It is TLS 1.3 only, always demands a client certificate issued by the Hub's own CA with the operator role, and serves a read-only subset of the API for one tenant.

```console
$ sysora hub enroll --tenant acme --name alice --role operator
sysora1.4b1c….9e07…
$ sysora hub join --role operator --identity ~/.config/sysora/alice.pem --token sysora1.4b1c….9e07… --address hub.example.com:7443
$ sysora hub hosts --tenant acme --remote hub.example.com:7444 --identity ~/.config/sysora/alice.pem
```

The token is presented on the host listener (`listen`, 7443 above), because enrollment is the same flow for both roles. The reads then go to `operator_listen` (7444). The operator certificate is valid for `operator_credential_lifetime` (30 days) and is not renewed: after it expires the operator enrolls again with a new token. A tenant holds at most 64 active operators, `sysora hub operators --tenant acme` lists them and `sysora hub revoke` ends one.

| Property | How it holds |
| --- | --- |
| Only operators connect | A host certificate is refused at the handshake and an operator certificate cannot open a host session. Revoked, expired and unknown credentials are refused before any byte of HTTP is read |
| One tenant | The tenant comes from the credential row. A `tenant` parameter naming another tenant is a 403 |
| Read only | `GET` of `/v1/status`, `/v1/tenants` (the own tenant only), `/v1/hosts`, `/v1/hosts/status`, `/v1/incidents` and `/v1/cases`. Another verb is a 405, another path a 404. Enrolling, revoking, listing operators, the pin, notifications and OpenTelemetry stay on the local socket, and `--remote` refuses them on the client |
| Bounded | One request per connection, a head of at most 8 KiB, no body and no pipelined bytes, one deadline over the whole exchange, `operator_max_connections` and `operator_max_per_address` |
| Logged | Every request, with the operator, the tenant, the address, the path and the status |

### Notifications

With the `notify` feature, a `[notify]` table in `hub.toml` defines channels that announce incidents the Hub accepts: when one opens, escalates, resolves or reopens. The Hub keeps no channel that is not configured and refuses the table in a build without the feature. The table is validated when the Hub starts, secrets included, so a typo is not found at three in the morning.

| Kind | Sends | Credential |
| --- | --- | --- |
| `webhook` | A JSON document, schema `sysora.notification/1`, with the event, the tenant, the host and the incident | `url`, or `url_ref`, and an optional bearer `token_ref` |
| `slack` | A text message: a title with the severity and the host, the summary, and the tenant, domain and incident ids | The webhook URL, through `url_ref` only |
| `teams` | The same for a Teams incoming webhook | The webhook URL, through `url_ref` only |
| `pagerduty` | An Events API v2 trigger, and a resolve with the same deduplication key | `routing_key_ref` |

Each channel has its own allowlist (`allow`, required), minimum severity, optional tenant filter, rate limit, queue, retries and worker thread. A destination must be `https://`, or `http://` to the local machine, and a redirect is never followed. Delivery is at least once: a dead destination is retried with backoff and jitter and honors `Retry-After`, and a restart of the Hub forgets which incidents it announced and can repeat a notification. The keys and every limit are in [configuration](configuration.md#the-hub-file) and the design is in [ADR 0064](adr/0064-notifications-and-opentelemetry-export-are-optional-hub-features.md).

```console
$ sysora hub notify status
$ sysora hub notify test hook --dry-run
$ sysora hub notify test hook
```

`hub notify test` exits 1 when the notification was not delivered, which makes it usable in a deployment check. The messages it sends are marked as tests.

### OpenTelemetry export

With the `otel` feature, an `[otel]` table in `hub.toml` sends what the Hub accepts to an OTLP/HTTP collector as JSON: each finding is a log record, each incident change is a log record, and the status summary of a host becomes four gauges, `sysora.agent.up`, `sysora.agent.ticks`, `sysora.agent.incidents.open` and `sysora.agent.governor` (the level is the attribute `sysora.governor.level`). Every item carries `sysora.tenant`, `sysora.host.id` and `host.name`. Duplicates and refused records are never exported, and a finding whose summary the agent removed gets its rule and phase as its body. The `signals` list picks `findings`, `incidents` and `metrics`. The queue drops its **oldest** item when it is full and counts it. The Hub does not store series, so host series (CPU, memory, disk) are not exported, and the agent has no OTLP sink.

```console
$ sysora hub otel status
$ sysora hub otel test --dry-run
$ sysora hub otel test
```

The choice of JSON over Protobuf was made by measurement, see [ADR 0064](adr/0064-notifications-and-opentelemetry-export-are-optional-hub-features.md). Delivery to a real collector was not tried, see [what was not measured](#what-was-not-measured).

### Executor authority

A Hub authority for the [executor](security.md#executor-controls), a Hub that decides whether an action may run on a host, is **not built**, and nothing in the Hub or the uplink can change a host. The `Authority` trait exists in `sysora-executor` and the executor treats an unreachable authority as a refusal. A Hub authority needs a request and an answer frame, which is a change of the wire protocol and the first message in which the Hub says something that a host acts on, and it needs its own threat analysis. [ADR 0065](adr/0065-operators-read-the-hub-over-a-second-listener.md) records the decision.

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
| Producers | The last status and its summary in the fleet view; a resent or reordered status never replaces a newer one; a new boot replaces it; another tenant cannot read it; a status is skipped, not queued, while the Hub is down; a case file arrives, a newer copy replaces it and it counts against the quota; the egress gate refuses an address the privacy policy does not allow; a real agent with an enabled investigation, through the real binary |
| Operators | An operator reads its own tenant over mutual TLS and gets a 403 for another; a host certificate, a revoked, retired or expired one, no certificate and another protocol are refused at the handshake; a write verb, an oversized head, a body, pipelined bytes, a stalled or slow client and a flood of connections are refused or cut; the real binary enrolls an operator, reads with `--remote` and is revoked |
| Notifications | Against a loopback server: an incident is announced once and its resolution once; a resent record does not notify twice; stale updates are dropped; the filters, the rate limit, a full queue, retries with `Retry-After`, a permanent error, a redirect, an oversized reply and a timeout; a secret that the destination echoes, in the URL, the path or a segment of it, never reaches the error text; the test endpoint, the dry run, the unknown channel; the table is validated before the Hub starts; the real binary lists and tests a channel |
| OpenTelemetry | Against a loopback collector that checks the OTLP JSON field names: log records for findings and incidents with their attributes, four gauges from a status, the `signals` list, a resent record exported once, the test endpoint and the dry run, retries, a `partialSuccess` reply, a full queue that drops the oldest, validation at start; the real binary prints the status and tests the export |
| Process streams | The real binary writes records to a `stdout` sink and a log line from a thread other than the main one while `run` is active, and the Hub end-to-end test runs the agent at the `info` level and finds `connected to the Hub` in its log. Before the fix in `main` all three failed, because the process held the stdout and stderr locks for its whole life |
| Features | Checked by hand with `cargo tree -e normal`, not by a test: the default build of `sysora-cli` holds no HTTP client, TLS stack or OpenTelemetry crate (91 crates, against 117 with `hub` and 132 with `hub` plus `notify` or `otel`). The Hub passes clippy and its tests with each of `notify`, `otel` and both |

The tests are in `crates/protocol`, `crates/transport`, `crates/spool`, `crates/uplink`, `crates/notify`, `crates/otel`, `crates/hub`, `crates/cli/tests/hub.rs` and `crates/cli/tests/streams.rs`. The Hub tests of notifications and OpenTelemetry need the `notify` and `otel` features of `sysora-hub`, which the dev-dependencies of `sysora-cli` turn on for `cargo test --workspace`. The CLI test needs `--features hub` to exercise the commands; without the feature it checks that the commands name the missing feature.

## What was measured

All numbers come from one machine on 2026-12-22: a laptop-class host with 8 hardware threads (an Intel Core i7-1165G7), 19 GiB of memory and Linux 7.0. It was shared with compilations and test runs of other work, so its load average was between 3 and 14 while the runs went on. The builds are release builds of this branch, and of its base commit where a comparison says so, with thin LTO and stripped, and all traffic is loopback. The numbers give an order of magnitude for that machine and promise nothing for another one.

**The Hub with a few hundred hosts.** `crates/hub/tests/scale.rs` runs a real Hub and N real uplinks in one process, enrolls the hosts, waits until every link is up and sends findings in batches of 25. The per-minute rate limit is raised so that only the Hub is measured. The test is ignored by default, and `SYSORA_SCALE_HOSTS` and `SYSORA_SCALE_RECORDS` change its size.

```sh
cargo test --release -p sysora-hub --test scale -- --ignored --nocapture --test-threads 1
```

| Hosts | Records per host | Ingest | Records per second | CPU during the ingest | Resident, links up | Resident, peak |
|---:|---:|---|---|---|---:|---:|
| 300 | 200 | 2.79 s, 2.30 s and 2.09 s in three runs | 21,475, 26,080 and 28,696 | 57%, 100% and 100% of one core | 40.2 MiB | 112 to 119 MiB |
| 600 | 100 | 1.50 s | 39,893 | 100% of one core | 72.4 MiB | 153.7 MiB |

The CPU and memory columns are for the whole test process, which holds the Hub and every simulated host, so they overstate the Hub alone. The process started at 7.3 MiB. Enrolling took 19 to 21 s for 300 hosts and 39 s for 600, about 15 hosts a second, and was not profiled. The two rows differ in the number of batches per host as well as in the number of hosts, so they are not a scaling curve.

**The agent with the uplink.** A release build with the `hub` feature ran against a loopback Hub with the default collectors, the models off and the status file on, at the 10 s interval. Each run waited 15 s and then read the CPU time and the resident memory of the process for 120 s. The clock ticks 100 times a second, so one tick is 0.01 s, which is 0.008% of the window.

| Run | Resident | Threads | CPU over 120 s |
|---|---:|---:|---|
| `[hub]` off | 9.4 and 9.2 MiB | 13 | 4 and 3 ticks, 0.033% and 0.025% |
| Uplink on, nothing produced | 10.8 MiB | 15 | 4 ticks, 0.033% |
| `send_status` every 10 s and `send_cases` | 11.1 MiB, twice | 15 | 6 ticks, 0.050%, twice |

In that session the uplink cost 1.4 to 1.6 MiB and two threads, `sysora-uplink` and the delivery thread of its sink. Sending a status every 10 s, the shortest period, added about 0.3 MiB and two ticks, which is at the resolution of the clock. The Hub held the last status of the host, with sequence 9 and 10 at the end of the two runs. The budget of the agent without models is 100 MiB ([budgets](budgets.md)).

**With the Hub off.** To check that a host without a Hub setting pays nothing, the default build of the base commit and of this branch ran with no `[hub]` section, interleaved, two runs each in another session: the base took 7.8 MiB twice with 13 threads and 4 ticks, this branch 7.7 MiB twice with 13 threads and 3 ticks. The same comparison with the `hub` feature compiled in gave 7.9 and 7.3 MiB for the base and 8.1 and 8.2 MiB for this branch, 13 threads in all four runs and 2 to 4 ticks. Two runs of one binary in one session differed by at most 0.6 MiB, but the `hub` build with the Hub off measured 9.2 and 9.4 MiB in the session of the table above, so a difference of less than about 1.5 MiB between two sessions on this shared machine is not evidence. Compare only rows of the same session.

**One producer call.** The two producers were timed on a real status report of an agent that had run five rounds on this machine, with the uplink connected to a loopback Hub: 500 status calls and 50 case file calls with a 30,000-byte text. The report was 25.2 KB of JSON and the Hub stored 25.0 KB of it after the redaction. In five runs a status call took 444, 545, 568, 698 and 823 µs, and a case file call 254, 314, 342, 463 and 466 µs. At the default period of 60 s that is under 0.0014% of a core, and at 10 s under 0.0082%. The agent of the footprint runs stored 26.5 KB, about 40% of the record bound of 64 KiB.

**What the features link.** `cargo tree -p sysora-cli -e normal` lists 91 crates for the default build, 74 of them external, with no HTTP client, TLS stack or OpenTelemetry crate. The `uplink` feature gives 103, `hub` gives 117 with 95 external, and `notify` or `otel` on top of `hub` gives 132 with 106 external. The two features share their 15 extra crates: `ureq` with its TLS stack and `aws-lc-rs` among the external ones, and `sysora-provider`, `sysora-provider-http` and `sysora-secret` among ours.

**The OTLP encoding.** The binary sizes, the dependency counts and the body sizes of the JSON and Protobuf choices are in decision 8 of [ADR 0064](adr/0064-notifications-and-opentelemetry-export-are-optional-hub-features.md).

**Binary size.** Stripped release builds for x86_64 glibc, with thin LTO, made with `cargo build --release -p sysora-cli`: the base commit of this work against its head.

| Build | Base | This branch | Growth |
|---|---:|---:|---:|
| default | 7,608,784 B | 7,681,632 B | 72,848 B, 0.96% |
| `--features hub` | 12,096,888 B | 12,483,448 B | 386,560 B, 3.2% |
| `--features hub,notify,otel` | not in the base | 16,386,680 B | 3,903,232 B over `hub` of this branch |

The default binary links none of the new crates and starts nothing new, but it is not the same size: it grew by 0.96%. How that growth splits between the hook, the configuration keys and the definitions of the new commands was not measured. The two optional features together add 3.9 MB to a Hub. Each alone was not built, and the cost was not split between the HTTP client and `aws-lc-rs`, the second TLS provider that `ureq` brings while the Hub's own TLS uses `ring`. Choosing the `ring` provider for `ureq` in `sysora-provider-http` is the first thing to try, and it was not tried because that crate is shared with the model providers. The table in [distribution](distribution.md#features) was measured on 2026-12-18 and has not been refreshed, so these builds are newer than it.

## What was not measured

- The Hub in a process of its own on a machine of its own, with hosts on other machines. The figures above put the Hub and every host in one process and use loopback.
- Behavior over a real wide-area network. The partition tests use loopback and a fault proxy.
- A run of days with hosts that come and go, a status every minute and case files. The longest run was a few minutes, so a slow leak would not show.
- The agent on a small host. The footprint ran on a machine with 19 GiB of memory, and a 2 GB host was not tried.
- A status of a host with thousands of mounts or cgroups. The shrinking of a document that does not fit is tested on synthetic documents and was not measured on such a host.
- Delivery to a real Slack, Teams or PagerDuty account and to a real OpenTelemetry collector. **Verify.** The tests use servers on loopback that check the shape the documentation of each service describes. Whether a real service accepts the requests needs an account or a collector, which this work did not have. A Teams channel that expects a Workflows URL is not supported.
