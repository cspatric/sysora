# sysora-graph

A bounded, temporal model of what runs on a host, built only from what the operating system exposes. Nothing in it knows an application, a framework or a product: it knows processes, control groups, systemd units, containers (by the shape of a cgroup path), sockets, mounts, devices, a short list of files you name, and the addresses of remote peers.

```text
scans ──▶ Graph ──▶ queries
            │
            ├─ entities   stable identity, lifecycle (first seen, last seen, ended), at most 6 short attributes
            ├─ observed   edges read from the system, each with its source and its own lifecycle
            ├─ inferred   edges proposed from data (kept in a different type, never mixed with observed)
            └─ timeline   bounded ring of what appeared, ended, opened, closed, expired or was evicted
```

## Identity

| Entity | Identity | Why it survives reuse |
| --- | --- | --- |
| process | pid and start time in clock ticks | a reused pid has a different start time, so it is a new entity |
| cgroup | the cgroup id (inode of its directory) | a deleted and recreated cgroup gets a new id |
| unit, container | the unit name, or the 64 hexadecimal digit id | derived from the cgroup path only |
| socket | network namespace and socket inode | the same inode in another namespace is another socket |
| listener | namespace, protocol, address and port | |
| mount | mount namespace and mount id | |
| device | major and minor number | |
| file | device and inode of a file named in the configuration | |
| peer | salted hash of the remote address, protocol and port | the address is kept in clear only when `peer_addresses = "clear"` |

## Observed and inferred

Observed relations are read from `/proc` and `/sys`: `parent_of`, `member_of` (process in cgroup), `subgroup_of`, `in_unit`, `in_container`, `owns` (socket owned by process, through the inode found in the descriptor table), `listens_on`, `connected_to` (two local sockets that are each other's remote end), `connected_to_peer`, `holds` (process holding a mount or a listed file) and `mounted_on`. An observed edge is `open` while it keeps being seen, `closed` when a scan that looked at the right place no longer sees it, and `expired` when nobody looked for longer than `edge_ttl`: expired means unknown, not absent.

Inferred edges (`co_varies`, `precedes`) carry a score, the method and the evidence window. They live in their own collection, are returned in their own field of a query result, and are produced only when a caller proposes them.

## What the graph refuses to guess

- A process that is missing from a partial listing is not ended; only a complete listing ends processes.
- A parent edge needs the parent to have started no later than the child, so a reused pid is not taken for a parent.
- A connection between two local sockets is drawn only when the swapped address pair matches exactly one socket. Ambiguity, such as address translation, leaves the remote end as a peer and is counted.
- Every query returns the `gaps` of the scans behind the relations it used: never scanned, unavailable, partial or stale.

## Bounds

Defaults come from `docs/budgets.md`: 20,000 entities, 100,000 edges, 2,000 inferred edges, an estimated 24 MiB, and a timeline of 8,192 events. When a bound is reached the graph evicts ended entities first, then the kinds that are cheapest to learn again (peers, sockets, listeners) before processes, mounts, devices and cgroups, and always the least recently seen. Pinned entities (the listed files, and anything a caller pins) are never evicted; if nothing can be evicted the insert is refused and counted.

```rust
use sysora_graph::{
    Completeness, EntityKey, Graph, GraphSettings, Listing, ProcessKey, ProcessRecord, ProcessScan,
    Relation, Scan,
};
use sysora_telemetry::Timestamp;

let mut graph = Graph::new(GraphSettings::default(), 7).unwrap();
let at = Timestamp::from_unix_millis(1_000);
let record = |pid: u32, parent: u32, started: u64| ProcessRecord {
    key: ProcessKey::new(pid, started),
    parent: Some(parent),
    name: format!("p{pid}"),
    state: 'S',
    cgroup: None,
};
graph.apply(&Scan::Processes(ProcessScan {
    at,
    listing: Listing::Truncated,
    completeness: Completeness::Complete,
    records: vec![record(1, 0, 10), record(20, 1, 50)],
}));

let child = graph.find(&EntityKey::Process(ProcessKey::new(20, 50))).unwrap().id;
let parent = graph.parent_of(child).unwrap();
assert_eq!(graph.get(parent).unwrap().key, EntityKey::Process(ProcessKey::new(1, 10)));
assert!(graph.edges().any(|edge| edge.relation == Relation::ParentOf && edge.is_open()));
```
