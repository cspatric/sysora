#![doc = include_str!("../README.md")]

mod apply;
mod attributes;
mod derive;
mod entity;
mod graph;
mod identity;
mod inferred;
mod query;
mod relation;
mod scan;
mod settings;
mod timeline;

#[cfg(test)]
mod apply_tests;
#[cfg(test)]
mod graph_tests;
#[cfg(test)]
mod query_tests;
#[cfg(test)]
mod testing;

pub use apply::ApplyReport;
pub use attributes::{Attribute, Attributes, MAX_ATTRIBUTES, MAX_VALUE_BYTES};
pub use derive::{Derived, depth as cgroup_depth, derive as derive_from_cgroup_path, parent_path};
pub use entity::{Entity, EntityId, Presence};
pub use graph::{Counters, CoverageRecord, Graph, GraphStats};
pub use identity::{
    CONTAINER_ID_LENGTH, ContainerId, DeviceNumber, EntityKey, EntityKind, FileKey, ListenerKey,
    MAX_NAME_BYTES, MountKey, PeerKey, ProcessKey, Protocol, SocketKey, UnitName,
};
pub use inferred::{EvidenceSpan, InferredEdge, InferredKind, Method};
pub use query::{
    Connection, Direction, Gap, MAX_DEPTH, MAX_NODES, Neighborhood, Remote, UnknownReason, View,
};
pub use relation::{Edge, EdgeState, Relation, RelationSet, Source};
pub use scan::{
    CgroupRecord, CgroupScan, Completeness, DescriptorReport, DescriptorScan, FileRecord, FileScan,
    Listing, MountRecord, MountScan, ProcessRecord, ProcessScan, Scan, SocketRecord, SocketScan,
    SocketState, SocketTable, Unavailable, peer_key,
};
pub use settings::{
    GraphSettings, HARD_MAX_BYTES, HARD_MAX_EDGES, HARD_MAX_ENTITIES, PeerAddresses,
    SettingsProblem,
};
pub use timeline::{Event, EventKind};
