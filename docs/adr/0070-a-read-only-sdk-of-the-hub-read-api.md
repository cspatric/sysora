# 0070. A read-only SDK of the Hub read API, with cursor paging and a change feed

- **Status:** Accepted
- **Date:** 2026-12-22
- **Deciders:** Project owner

## Context

The Hub serves a read API on a Unix socket and, since [ADR 0065](0065-operators-read-the-hub-over-a-second-listener.md), on a second listener for operators. Anything that wants to read the fleet, such as the Console ([ADR 0071](0071-the-console-is-a-server-rendered-read-only-view-over-the-sdk.md)), a script or another program, had to hand-write the HTTP, the bounds and the error handling. Those clients read text that comes from monitored hosts and from a Hub that may be misconfigured, so every one of them needs the same limits.

The API as it was returned whole lists: every host of a tenant and every incident up to a `limit`, with no way to continue, and no way to ask "what changed since I last looked".

## Decision

1. **A new crate, `sysora-sdk`, a typed client that can only read.** Its methods map to the six routes the operator listener serves: Hub status, tenants, hosts, the last status of a host, incidents and one incident, and the case file of an incident. It builds only `GET` requests, so there is no method to write, enroll, revoke or reconfigure anything. The agent does not link it.
2. **Two transports, one TLS stack.** The local Unix socket, where the client must name a tenant because the socket serves every tenant, and the operator listener over mutual TLS, through `sysora-transport` (the same pin, the same certificate handling and the same ALPN). The SDK adds no second TLS implementation. The identity is loaded from the PEM file that `sysora hub join --role operator` writes, and nothing prints or logs it: the `Debug` output of a client shows the host id, the tenant and the pin, never the key or the certificate.
3. **The bounds are part of the type.** `Limits` has a default and a hard ceiling for each of: page size (100, at most 1000), items collected in one call (10 000, at most 100 000), reply body (16 MiB, at most 64 MiB), reply head (16 KiB, at most 64 KiB), and three timeouts, for the connection, for the request until the head arrives, and for the body, each with an absolute deadline so that a server that sends one byte at a time cannot stretch it. A `Content-Length` that is above the cap is refused before a byte of the body is read.
4. **The reply parser refuses what it does not need.** No `Content-Length` or more than one, a transfer or content encoding, an interim `1xx` reply, a folded or malformed header and more than 100 headers are protocol errors. A `3xx` reply is reported as `Redirect` and is never followed, so a hostile Hub cannot send the client, or the client's credential, somewhere else. An error message from the Hub is cut to 200 characters and loses its control characters before it reaches the caller.
5. **Typed errors, lenient models.** One error type separates configuration, connection, TLS, timeouts by phase, size, protocol, redirect, status, forbidden (a tenant the credential does not cover) and JSON. The reply models ignore fields they do not know and tolerate a field of the wrong type in a host row (the status summary, the resource labels, the spool report). An incident whose stored record cannot be read is returned with its raw record, so that nothing is hidden.
6. **The read API gets additive paging and a change feed.** Hosts take `limit`, `after` and `host`; incidents take `limit`, `before`, `id` and `since`; both return `next`; incident rows carry `received_ms`. Cursors are opaque text that the Hub validates and scopes to the tenant of the request, so a cursor cannot cross tenants. A list is ordered newest first by `(updated_ms, host_id, id)`; a feed is ordered by `(received_ms, host_id, id)`, so an incident that is updated or resolved reappears in the feed and a record delivered late with an old timestamp is still seen. Without the new parameters, the old requests return what they returned, plus the new fields.
7. **`follow` is polling, not streaming.** A `Follower` asks for what changed after its cursor, at most once per `follow_interval` (default 5 s, never below 500 ms), and moves the cursor only after a page was read in full. It reports the latest state of each incident that changed, not every transition between two polls.
8. **No findings route.** The Hub stores findings in its `records` table but has no index on their time, so a read would scan the table while holding the store lock that ingest shares. Findings reach the SDK only as members of incidents. The uplink does not forward shadow records either, so the Hub holds none.

## Alternatives considered

- **Let each client use the Hub crate's own `request_remote`.** It caps a reply at 16 MiB but knows no paging, no timeout by phase, no redirect rule and no typed errors, and it would make every client depend on the Hub.
- **A generated client from a schema.** The Hub has no machine-readable description of its API, and writing one is a larger change than the routes it would describe.
- **Offset paging.** It repeats or skips rows while ingest writes, which is the normal state of a Hub.
- **A streaming feed (server-sent events or a long poll).** The listener serves one request per connection with a deadline, on purpose ([ADR 0065](0065-operators-read-the-hub-over-a-second-listener.md)), and the Unix API is single-threaded. A held connection would starve it.
- **An asynchronous client.** The workspace has no async runtime and the Hub does not need one for a request per connection.

## Consequences

- **Positive:** a program can read a tenant in bounded memory and time, with one error type, and cannot change anything. The paging fixes a real limit of the API for large tenants.
- **Negative:** the SDK and the Hub must evolve together for the two additive parameters; an older Hub ignores `limit`, `after`, `before`, `since` and `id`, and the SDK then sees a reply without `next` and treats it as the last page, or refuses a feed that has no cursor. One request opens one connection and one handshake. A feed that skips intermediate states is not an audit log.
- **Follow-ups:** the SDK was tested against the real Hub on loopback and against a scripted hostile server. It was not tested against a Hub behind a proxy or over a lossy network. A findings route needs an index and its own ADR.
