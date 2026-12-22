# 0064. Notifications and OpenTelemetry export are optional Hub features on the provider HTTP client

- **Status:** Accepted
- **Date:** 2026-12-22
- **Deciders:** Project owner

## Context

The Hub stores incidents and findings and answers questions about them, but an operator has to ask. Two outbound paths were missing: telling a person when an incident opens, escalates or resolves, and handing the same facts to an observability stack that the operator already runs.

Both paths send data off the machine, to a destination that someone typed into a file, and both are optional. The requirements follow from the project's rules. Nothing may change for a Hub that does not use them, and the agent must not gain a dependency. Secrets (webhook URLs, tokens, routing keys) must not sit in `hub.toml`. A destination must be on a list the operator wrote. A slow or dead destination must never slow the ingest of records. A reply from the destination is untrusted data.

The workspace already has a small blocking HTTP client built for the model providers ([ADR 0032](0032-thin-adapters-on-one-http-client.md)): rustls, strict timeouts, bounded bodies, no redirects, no proxy from the environment, and a scrubber for secrets that a server echoes back.

## Decision

1. **Two crates, two Hub features.** `sysora-notify` (feature `notify`) and `sysora-otel` (feature `otel`) are libraries with no knowledge of the Hub's store. Both depend on the workspace crates `sysora-provider`, `sysora-provider-http`, `sysora-redact`, `sysora-secret` and `sysora-telemetry`, and on external crates that the Hub already links (`serde`, `serde_json`, `thiserror`, `toml`, `tracing`), plus `zeroize` for `sysora-notify`. The Hub passes them plain events. A build without the feature refuses the matching table at start-up instead of ignoring it.
2. **The base agent is unchanged, and this was checked.** `cargo tree -e normal` for `sysora-cli` counts 91 distinct crates with default features, 117 with `hub`, and 132 with `hub` plus either one of the two features. The default closure holds no `ureq`, `rustls`, `aws-lc-rs`, `sysora-notify`, `sysora-otel`, `opentelemetry*`, `tonic` or `prost`. The 15 crates that either feature adds to a Hub are the HTTP client and what it needs (`ureq`, `ureq-proto`, `http`, `httparse`, `bytes`, `log`, `percent-encoding`, `utf8-zero`, `webpki-roots`, `aws-lc-rs`, `aws-lc-sys`) and the three workspace crates `sysora-provider`, `sysora-provider-http` and `sysora-secret`, plus the feature crate itself.
3. **Notification channels:** `webhook` (a JSON document with the schema `sysora.notification/1`), `slack`, `teams` and `pagerduty` (Events API v2, a trigger when an incident opens or escalates and a resolve with the same deduplication key when it ends). Email is not supported: sending mail safely needs an SMTP client with TLS and authentication, and no small audited crate was chosen. A webhook reaches a mail gateway when one is wanted.
4. **A destination is safe by construction, not by hope.** `allow` is required and lists the hosts, `*.suffix` names, addresses or CIDR ranges the channel may reach; the policy is default deny and the loopback machine is always allowed, so tests need no list. The URL must be `https://`, or `http://` to a loopback address; a user name, a query or a fragment in it is refused; redirects are never followed; a reply of more than 16 KiB (64 KiB for OTLP) is refused. Secrets are references (such as `env:NAME` or `file:/path`) resolved at start and again at each delivery, so a rotated file works without a restart and an unresolvable one stops the Hub at start. The webhook URL of Slack and Teams is itself a credential and is accepted only through `url_ref`.
5. **A secret the destination echoes is removed from the error.** The client scrubs the full URL; a destination that echoes only the path would still leak it, so the sender also watches the path and each path segment of six characters or more. A test found that gap and drove the fix.
6. **Delivery is at least once and bounded.** A tracker keeps the state of each incident (opened, escalated, resolved, reopened) and drops stale updates. It lives in memory, holds at most 10,000 incidents and is lost when the Hub restarts, so a restart can repeat a notification. Each channel has its own queue (256 by default, at most 10,000), its own worker thread, a sliding 60-second rate limit and retries with exponential backoff and jitter on errors that can succeed later, honoring `Retry-After` up to 60 seconds. When a queue is full the new event is refused and the incident state is not committed, so the next update tries again. Nothing on the ingest path waits for a channel.
7. **OTLP over HTTP with JSON.** Findings and incidents become log records, and the status summary of a host becomes four gauges (`sysora.agent.up`, `sysora.agent.ticks`, `sysora.agent.incidents.open`, `sysora.agent.governor`). The queue drops the **oldest** item when it is full and counts it, because for telemetry the newest data is the most useful. The `signals` list selects `findings`, `incidents` and `metrics`, a bearer token or a named header carries the credential, and a `partialSuccess` reply is counted as rejected.
8. **JSON, not Protobuf, by measurement.** Three minimal exporters were built in a scratch crate on 2026-12-22 with the release profile of the workspace (thin LTO, one codegen unit, stripped symbols) on the development machine (8 cores, 19.7 GB):

   | Encoding | Stripped binary | New crates in the normal closure |
   | --- | ---: | --- |
   | JSON with `serde_json`, written by hand | 369,352 bytes | none in the Hub (11 for the scratch crate, all of them already in the Hub) |
   | Protobuf with `prost` and hand-written messages | 333,608 bytes | 6 more (`prost`, `prost-derive`, `anyhow`, `bytes`, `either`, `itertools`) |
   | Protobuf with the official `opentelemetry-proto` types | 343,960 bytes | about 35 more (a `tokio` and `tonic` stack, `opentelemetry`, `tracing`, `tower` and others) |

   One thousand identical log records took 203,055 bytes as JSON and 73,940 bytes as Protobuf, 2.7 times less, and one record 366 against 118 bytes. The standalone JSON binary is 36 KB larger than the hand-written Protobuf one; the cost of either inside the Hub binary was not measured. The Hub sends a few hundred records a minute at most, so the larger body is not a cost anyone will see, while a new dependency tree is. JSON field names follow the OTLP mapping: lowerCamelCase keys, nanosecond times and 64-bit integers as decimal strings, enums as integers.

## Alternatives considered

- **Protobuf through `prost` and hand-written messages.** 6 new crates and a smaller body. Rejected for the dependency, since the measured size difference is the wrong way round for the binary and the body size does not matter at this volume. The decision is reversible: the exporter has one encoding module.
- **The official OpenTelemetry SDK or `opentelemetry-proto`.** It brings an async runtime, gRPC and about 35 crates into a project that has none of them, for four metrics and two log kinds.
- **An OTLP sink in the agent.** The agent would carry an HTTP client and a credential. The Hub already receives what the agent knows, and the Hub is where a credential for a collector belongs. Not built.
- **Export host series from the Hub.** The Hub does not store series, only the status summary, so there is nothing to export. Not built.
- **One crate for both.** They share nothing but the HTTP client, and a Hub that wants only one should not compile the other.
- **Email, or a generic SMTP channel.** See the decision above.
- **Persist the tracker.** A table of notified states would remove the repeat after a restart, at the cost of a store migration and a second source of truth. Deferred until someone is bitten by the repeat.

## Consequences

- **Positive:** an operator gets alerts and telemetry through channels they already use; the destination list, the TLS requirement and the secret handling are enforced when the Hub starts, not at the first incident; a Hub without the features is the Hub it was.
- **Negative:** the allowlist compares the host text of the URL and does not resolve the name, so a name on the list that points at an internal address is reachable. List only names you control. Teams "Workflows" URLs carry a query string and are not accepted. A restart can repeat a notification. The JSON body is 2.7 times the Protobuf one. Enabling a feature adds the 15 crates above, among them `aws-lc-sys`, which is built from C, and a Hub with both features is 16,386,680 bytes against 12,483,448 with `hub` alone, 3,903,232 bytes more (stripped, thin LTO, x86_64 glibc, measured on 2026-12-22).
- **Follow-ups:** **Verify** delivery to the real services. The tests use a loopback server that checks the request, so a real Slack, Teams, PagerDuty or collector endpoint over a public CA was not tried, and a collector that accepts only `application/x-protobuf` is not supported. Split the 3.9 MB between the HTTP client and the second TLS provider (`ureq` brings `aws-lc-rs`, the Hub's own TLS uses `ring`), and try the `ring` provider in `sysora-provider-http`, which is shared with the model providers. Reconsider Protobuf if a backend demands it.
