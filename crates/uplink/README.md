# sysora-uplink

The agent side of the Hub link. It plugs into the agent as an ordinary sink and adds one thread. Nothing in the host build depends on it: the CLI links it only when the `uplink` feature is on.

## What it does

- `HubSink` is a `Sink`. `publish` redacts each record, serializes it and pushes it on a bounded in-memory queue. It never touches the disk or the network, so a slow disk or a dead Hub cannot stall a collection round.
- One worker thread (`sysora-uplink`) moves records from the queue into the on-disk spool (`sysora-spool`), connects to the Hub with mutual TLS (`sysora-transport`), sends one batch at a time and removes records from the spool only after the Hub acknowledges them.
- On any failure the worker backs off with exponential delay and jitter. A refused credential (revoked, expired, unknown) waits at the longest delay.
- `HubVitals` is an observer that publishes the `agent.hub.*` series, and the sink reports the same state in the status file.
- `HubOutbound` implements the `Outbound` hook of the agent for two optional producers, both off by default: a status snapshot every `status_period` while the link is up, and each case file an investigation finishes. No snapshot is produced while the link is down; one that was already queued shares the queue and the spool with the records. A snapshot goes through the same redaction as a record, and is shrunk to the record bound by emptying its largest unprotected fields, whose names it lists in `omitted`. Case files are limited to 60 per minute and use the queue and the spool of the records. The producers run inside the agent's round, enqueue only and add no thread. See [ADR 0063](../../docs/adr/0063-the-agent-sends-status-and-case-files-through-an-outbound-hook.md).

## Bounds

| Resource | Bound |
|---|---|
| Queue | `queue_max_records` records and 4 MiB; the oldest record is dropped and counted when full |
| Spool | `spool_max_mb` and `spool_max_records`; the oldest segment is dropped and counted when full |
| Batch | `batch_max_records` records and the frame limit the Hub announces |
| Threads | one |
| Listening sockets | none, the agent only dials out |

## Redaction

The `Redactor` trait runs on every record before it is queued. `Strict` is the default: it empties the free-text `summary` of findings and incident members and replaces every label value that is not a short identifier by a stable pseudonym (`h:` and 16 hex digits of its SHA-256). A pseudonym is not encryption: a low-entropy value can be recovered by guessing. `Passthrough` keeps records unchanged. Provide your own implementation to `start` for any other policy. A status snapshot also passes through `redact_status`, which strips the member summaries and masks the labels of the incidents in it, and then through the text redactor of `sysora-redact` on every string.

## Library use

```text
let parts = sysora_uplink::start_from_config(&config.hub, version)?;
let builder = Agent::builder(config).sink(parts.sink).observer(parts.vitals);
let agent = builder.build()?;
parts.uplink.describe(agent.boot_id(), agent.resource());
```

`Uplink::stop` flushes the queue into the spool, says goodbye to the Hub and joins the thread, waiting at most three seconds.
