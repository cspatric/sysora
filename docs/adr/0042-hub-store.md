# 0042. Hub store: SQLite with the tenant in every key

- **Status:** Accepted
- **Date:** 2026-12-18
- **Deciders:** Project owner

## Context

The Hub keeps what hosts send: findings, incident states, status snapshots and case files, per tenant and per host, and answers the read API ([hub](../hub.md)). It must deduplicate at-least-once delivery on `(host, boot_id, seq)` ([ADR 0040](0040-hub-wire-protocol.md)), keep tenants apart by construction, survive a restart and apply retention and quotas. It must be a library that links into one binary, because the Hub is a single process in a container.

Three candidates were measured on 2026-12-18 on the development machine, one run each, with the same synthetic load: 20 hosts, 10,000 records of about 440 bytes each, 20,000 incident upserts and 100 case files of 64 KiB, written in batches of 100 per transaction, with 10 percent of the batches inserted a second time to exercise deduplication. The measurements are of the candidates in isolation, not of the Hub.

| Candidate | Insert time | Disk | Resident memory | Queries |
| --- | ---: | ---: | ---: | --- |
| SQLite through `rusqlite` 0.40 with the bundled library, as measured | 7.3 s | 130.5 MiB | 6.8 MiB | duplicate check 71 ms for the re-inserted 10 percent, open incidents 81 µs, latest 100 records of a host 96 µs, one case file 121 µs |
| `redb` 2.6 | 9.8 s | 257.5 MiB | 72.7 MiB | needs hand-written indexes |
| Own append-only segments | 6.0 s | 92.2 MiB | 9.3 MiB | none: every query would be a scan or a second index to build |

The table was measured with `rusqlite` 0.40. The crate is now 0.44 with SQLite 3.55.0, which fixes RUSTSEC-2026-0459. The Hub tests pass unchanged, and the table was not measured again.

## Decision

1. **SQLite through `rusqlite` with the bundled library**, in the `sysora-hub` crate only. The agent never links it. The library is MIT licensed and compiled from C by the build; `ring` already needs a C compiler in the build.
2. **The tenant is part of every primary key and every function takes a `&TenantId`.** There is no store function that reads without a tenant, so a query that forgets the tenant does not compile. Tests insert colliding host names and incident ids in two tenants and check that neither sees the other, at the store and through the API.
3. **Deduplication is the primary key.** A record is `INSERT … ON CONFLICT DO NOTHING` on `(tenant, host, boot_id, seq)`. A case file and a status snapshot are idempotent: the one with the later `at_ms` wins. An incident is an upsert on `(tenant, host, incident id)`.
4. **Incidents of a previous boot are not guessed.** When an incident's boot id differs from the host's current boot id, the API reports the state `unresolved_at_restart` instead of inventing a resolution.
5. **Bounds.** Retention deletes by received time (`retention_days`, default 30) in a periodic sweep. A per-tenant byte quota (`max_tenant_mb`, default 1,024) turns further records into `Rejected` outcomes with a reason. A per-host token bucket (`records_per_minute`, default 6,000) answers `Deferred` with a retry time. `max_hosts_per_tenant` (default 1,000) limits enrollment. Connections are one thread each with a `max_connections` bound (default 256) and no async runtime.
6. **Clock skew is measured, not corrected.** The Hub stores the agent clock minus the Hub clock for each host from the Hello message and reports it in the host list.

## Consequences

- Insert speed is the cost: SQLite was about 22 percent slower than the append-only segments in this load and used about 42 percent more disk, and in return the Hub gets indexes, transactions and queries without writing them. The load was 220,000 writes in 7.3 s on one thread. The sustained throughput of the real Hub with many connections is not measured.
- The Hub adds a C build step through `libsqlite3-sys`. The host agent does not.
- A single SQLite file is a single writer. The Hub serializes writes behind one connection; a Hub that outgrows one machine needs a different store behind the same function set, which is the reason the store is one module with a narrow interface. Horizontal scaling is not built.
- The disk is not encrypted by the Hub. Records hold what the agent chose to send under the [redaction default](../hub.md#what-leaves-the-host); disk encryption is the operator's concern.

## Alternatives considered

- **`redb`.** Pure Rust and simple, but it used twice the disk and ten times the memory in the measurement and has no query layer.
- **Own segment files.** The smallest and fastest to write, but they would reimplement indexes, deduplication and retention; the agent spool already is such a file and is bounded, which is the right shape for a queue, not for a queryable store.
- **PostgreSQL.** The right answer for a large service and a heavy dependency for a Hub that is meant to start with one container. It can be added behind the same store interface.
