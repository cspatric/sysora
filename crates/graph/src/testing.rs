use std::net::SocketAddr;

use sysora_telemetry::Timestamp;

use crate::{
    Completeness, EntityId, EntityKey, Graph, GraphSettings, Listing, ProcessKey, ProcessRecord,
    ProcessScan, Protocol, Relation, Scan, SocketKey, SocketRecord, SocketState, SocketTable,
};

pub(crate) fn at(milliseconds: u64) -> Timestamp {
    Timestamp::from_unix_millis(milliseconds)
}

pub(crate) fn graph() -> Graph {
    Graph::new(GraphSettings::default(), 7).unwrap()
}

pub(crate) fn graph_with(settings: GraphSettings) -> Graph {
    Graph::new(settings, 7).unwrap()
}

pub(crate) fn record(pid: u32, parent: u32, started: u64, cgroup: Option<&str>) -> ProcessRecord {
    ProcessRecord {
        key: ProcessKey::new(pid, started),
        parent: Some(parent),
        name: format!("proc{pid}"),
        state: 'S',
        cgroup: cgroup.map(str::to_owned),
    }
}

pub(crate) fn processes(time: u64, listing: Listing, records: Vec<ProcessRecord>) -> Scan {
    let completeness = match &listing {
        Listing::Complete(pids) => Completeness::partial(
            u32::try_from(records.len()).unwrap(),
            u32::try_from(pids.len()).unwrap(),
        ),
        Listing::Truncated => Completeness::Partial { examined: 0, total: 1 },
        Listing::Unavailable(reason) => Completeness::Unavailable { reason: *reason },
    };
    Scan::Processes(ProcessScan { at: at(time), listing, completeness, records })
}

pub(crate) fn complete(time: u64, records: Vec<ProcessRecord>) -> Scan {
    let pids = records.iter().map(|record| record.key.pid).collect();
    processes(time, Listing::Complete(pids), records)
}

pub(crate) fn process_key(pid: u32, started: u64) -> EntityKey {
    EntityKey::Process(ProcessKey::new(pid, started))
}

pub(crate) fn id_of(graph: &Graph, key: &EntityKey) -> EntityId {
    graph.find(key).unwrap().id
}

pub(crate) fn socket(
    netns: u64,
    inode: u64,
    protocol: Protocol,
    local: &str,
    remote: &str,
    state: SocketState,
) -> SocketRecord {
    SocketRecord {
        key: SocketKey::new(netns, inode),
        protocol,
        local: local.parse::<SocketAddr>().unwrap(),
        remote: remote.parse::<SocketAddr>().unwrap(),
        state,
    }
}

pub(crate) fn table(
    netns: u64,
    completeness: Completeness,
    sockets: Vec<SocketRecord>,
) -> SocketTable {
    SocketTable { netns, completeness, sockets }
}

pub(crate) fn edges_of(graph: &Graph, relation: Relation) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = graph
        .edges()
        .filter(|edge| edge.relation == relation && edge.is_open())
        .map(|edge| {
            (
                graph.get(edge.from).unwrap().key.to_string(),
                graph.get(edge.to).unwrap().key.to_string(),
            )
        })
        .collect();
    found.sort();
    found
}
