# sysora-notify

Incident notifications for the Sysora Hub. The crate turns the incident records that hosts send to the Hub into messages for a chat room, a pager or a generic webhook. The Hub links it only when it is built with the `notify` feature. The agent never depends on it, and a Hub built without the feature refuses a `[notify]` table in its configuration instead of ignoring it.

## Channels

Each channel has a `kind` that fixes the request it sends. Every request is an HTTPS `POST` with a JSON body.

| `kind` | Body | Credential |
| --- | --- | --- |
| `webhook` | `sysora.notification/1` JSON: `id`, `event`, `sent_at_ms`, `tenant`, `host`, `incident`, `summary` | optional `token_ref`, sent as a bearer token |
| `slack` | `{"text": ...}` with `&`, `<` and `>` escaped so a summary cannot make a link or a mention | the webhook URL itself, through `url_ref` |
| `teams` | a legacy `MessageCard` with a title, a colour, the summary and a fact table, Markdown characters escaped | the webhook URL itself, through `url_ref` |
| `pagerduty` | Events API v2: `trigger` for an opened or escalated incident, `resolve` for a resolved one, `dedup_key` `sysora/<tenant>/<host>/<incident>` | `routing_key_ref`, spliced into the body only while it is sent |

Email is not supported. See ADR 0064.

## Configuration

The Hub reads the table from `hub.toml`. Unknown keys are refused, and so is a literal secret: URLs that carry a secret, tokens and routing keys are references (`env:NAME`, `file:/absolute/path`, `credential:name`) resolved when the Hub starts and again for every delivery.

```toml
[notify]
queue = 256

[[notify.channels]]
name = "ops-chat"
kind = "slack"
url_ref = "credential:slack-webhook"
allow = ["hooks.slack.com"]
min_severity = "warning"
tenants = ["acme"]
rate_per_minute = 30
retries = 3
retry_backoff = "1s"
timeout = "10s"
dry_run = false
```

| Key | Default | Limit |
| --- | --- | --- |
| `queue` | 256 | 1 to 10000 events per channel |
| `channels` | none | at most 16, names unique, `[a-z0-9][a-z0-9_-]{0,31}` |
| `url` or `url_ref` | required, exactly one; `slack` and `teams` accept only `url_ref` | at most 2048 bytes, `https://`, or `http://` to this machine only, no user name, query or fragment |
| `allow` | required | 1 to 32 egress rules (host, `*.suffix`, address, CIDR, optional port); the destination must match one, and this machine is always allowed |
| `min_severity` | `warning` | `info`, `warning` or `critical` |
| `tenants` | all | at most 64 names |
| `rate_per_minute` | 30 | 1 to 600 admissions in any sliding 60 seconds |
| `retries` | 3 | 0 to 5 more attempts after the first |
| `retry_backoff` | `1s` | 10ms to 30s, doubled per attempt, capped at 60s, jittered 0.5 to 1.5 times |
| `timeout` | `10s` | 1s to 60s for the whole request, reply included |
| `dry_run` | `false` | renders and counts, sends nothing |

A validation failure names the channel and the key and never prints a URL or a secret. A URL that comes from `url_ref` is also scrubbed from error text, as a whole and by path segment, in case the destination echoes it.

## What a channel does with an incident record

1. Records below `min_severity`, or from another tenant, are counted as `filtered`.
2. The incident is looked up by tenant, host and incident id. A new incident is `opened`, a higher severity is `escalated`, a resolution is `resolved`, an incident that comes back after a resolution is `opened` again, and everything else (same severity, lower severity, repeated delivery, an update older than the last one seen) is counted as `deduplicated`.
3. A full queue refuses the event (`dropped`), and so does an exhausted rate limit (`rate_limited`). Neither commits the dedup state, so the next update of the incident is announced.
4. A worker thread per channel renders the message, redacts the free text, and posts it. A connection failure, a timeout, a 429 and a 5xx are retried with backoff and jitter, honouring `Retry-After` up to 60 seconds. Any other 4xx, a redirect (never followed), an oversized reply (more than 16 KiB) or an invalid URL fails at once and is counted as `failed`.

Counters per channel: `queued`, `sent`, `failed`, `retried`, `dropped`, `rate_limited`, `deduplicated`, `filtered`, `rehearsed`, plus the queue depth, the number of tracked incidents and the last error, which is redacted and cut to 300 characters.

The dedup table holds at most 10000 incidents per channel, in memory. It is not persisted, so after a Hub restart an incident that is still open is announced again on its next update. A `pagerduty` channel ignores the repeat through its `dedup_key`. A webhook receiver can drop it through the stable `id`.

## Testing a channel

`Notifier::test` renders a test incident and sends it once, without the queue, the dedup table or the rate limit, and reports the status or the error. With `dry_run` it only renders. A `pagerduty` test sends a trigger and then a resolve for the same key, so no incident stays open. The routing key is masked in the rendered text.

## Not covered

- Real HTTPS delivery to a public service is **Verify**: the tests run against local mock servers over loopback HTTP, because the HTTP client trusts the public web roots only and a locally generated certificate cannot be tested.
- Teams Workflows URLs, which hold a query string, are refused by the URL rule.
- Delivery is at least once. A timeout after the destination accepted a message sends it again.
