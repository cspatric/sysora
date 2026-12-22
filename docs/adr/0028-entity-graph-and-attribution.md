# 0028. A bounded temporal entity graph fed by scans, with observed and inferred edges apart

- **Status:** Accepted
- **Date:** 2026-12-18
- **Deciders:** Project owner

## Context

Series name resources, not the things that use them. To say why a host misbehaves, the agent needs to know which process, cgroup, unit, container, socket, mount or file a number belongs to, and how they relate, using only what the OS exposes. The target map named a crate `sysora-entities` for the entity table and the temporal graph. Constraints: no application or framework names and no hand-written dependency maps, unknown must stay unknown, pids are reused, and the agent runs on hosts of 2 to 4 GB, where [the budgets](../budgets.md) give the registry and graph 24 MiB, at most 20,000 nodes and 100,000 edges.

## Decision

We will add the crate `sysora-graph` (layer L2, one crate for the entity table and the graph) and make collectors feed it through typed scans, not through series.

- Identity is the kernel's: pid with start time, cgroup inode, socket by network namespace and inode, mount by mount namespace and id, file by device and inode. A reused pid is a new entity. Units and containers are derived from the shape of the cgroup path only.
- A scan states how complete it was (complete, partial, capped, unavailable with a reason). Only a complete read may end an edge, and a query returns the gaps of the sources it relied on.
- Observed edges (read from the OS) and inferred edges (hypotheses with a score and a method) are stored and queried apart. Nothing in the repository produces an inferred edge, see Consequences.
- Everything is bounded: entities, edges, inferred edges, the change timeline and estimated bytes, with eviction by ended state, kind and recency, and pinned entities that are never evicted. Remote peers are keyed hashes by default.
- `CollectContext::observe` carries scans out of a collector, `CollectionReport::scans` returns them, and the process scan and the cgroup discovery are opt-in (`collectors.process.scan`, `collectors.cgroup.discovery.enabled`, both off by default).

## Alternatives considered

- **Put entities in `sysora-collectors`.** Rejected: the graph is consumed by probes and cognition, which must not depend on the collectors' parsing.
- **Name the crate `sysora-entities`.** Not chosen: the brief asked for `sysora-graph`, and one crate holds both parts.
- **Encode attribution as series labels only.** Rejected: relations (who holds which socket) are not series, and per-process series without a bound break the cardinality limit. The scan publishes only the top K per family, and everything else reaches the graph.
- **A static service dependency map.** Rejected by the rules of the project: it would be hand-written and wrong on other hosts.

## Consequences

- **Positive:** every edge has provenance (the source scan and its time), staleness is visible, memory is bounded and measured: about 19.6 MiB at 19,587 entities and 98,884 edges, against the 24 MiB budget.
- **Negative:** attribution of a mount to a process is by path prefix inside a representative mount namespace, which is an approximation. A non-root agent cannot read descriptors, `io` or namespace links of other users' processes, and the graph then records the gaps, not edges. The scan costs CPU: about 50 ms of a pass over 440 processes on one loaded development machine, with the default time budget as the ceiling.
- **Experiment E8 (observed edges), a fixture result.** `crates/collectors/tests/graph_feed.rs` generates 12 hosts of 30 to 150 processes with a random parent tree, four cgroups and up to three sockets per process, runs the real collectors over each fixture for three rounds, applies the scans to the graph and compares the open parent, cgroup membership and socket ownership edges with the generator's truth. Complete hosts: recall 1.00 and precision 1.00. Hosts where a fifth of the descriptor directories are denied and some pids are reused with orphans reparented: recall 1.00 against the readable truth and precision 1.00. This meets the targets of 0.95 and 0.99 on these fixtures only. The fixtures were written by the same author as the parsers, they have one network namespace, no NAT and no mount namespaces beyond one, so the numbers say that the pipeline is consistent and not that it is right on real hosts. Edges that an unreadable directory hides are not counted as misses, because the graph reports them as a gap and not as an edge.
- **Follow-ups:** the inference of edges from correlation was not built, so there is no evaluation against a correlation baseline and inferred edges stay off. The graph is not yet measured on a production host.
