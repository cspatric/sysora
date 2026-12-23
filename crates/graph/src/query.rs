use std::collections::{HashSet, VecDeque};

use serde::Serialize;
use sysora_telemetry::Timestamp;

use crate::relation::Link;
use crate::timeline::Event;
use crate::{
    Completeness, Edge, EdgeState, Entity, EntityId, EntityKey, EntityKind, Graph, InferredEdge,
    Relation, RelationSet, Source, Unavailable,
};

pub const MAX_DEPTH: u8 = 4;
pub const MAX_NODES: usize = 4_096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum UnknownReason {
    NeverScanned,
    Unavailable { cause: Unavailable },
    Partial { examined: u32, total: u32 },
    Capped { examined: u32 },
    Stale { age_ms: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Gap {
    pub source: Source,
    pub reason: UnknownReason,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Direction {
    Outgoing,
    Incoming,
    #[default]
    Both,
}

impl Direction {
    const fn allows(self, outgoing: bool) -> bool {
        match self {
            Self::Both => true,
            Self::Outgoing => outgoing,
            Self::Incoming => !outgoing,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Neighborhood {
    pub depth: u8,
    pub relations: RelationSet,
    pub direction: Direction,
    pub include_inactive: bool,
    pub include_inferred: bool,
    pub max_nodes: usize,
}

impl Default for Neighborhood {
    fn default() -> Self {
        Self {
            depth: 1,
            relations: RelationSet::all(),
            direction: Direction::Both,
            include_inactive: false,
            include_inferred: false,
            max_nodes: 256,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct View {
    pub root: EntityId,
    pub nodes: Vec<EntityId>,
    pub edges: Vec<Edge>,
    pub inferred: Vec<InferredEdge>,
    pub truncated: bool,
    pub gaps: Vec<Gap>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "side", rename_all = "snake_case")]
pub enum Remote {
    Local { socket: EntityId, owner: Option<EntityId> },
    Peer { peer: EntityId },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Connection {
    pub socket: EntityId,
    pub remote: Remote,
}

impl Graph {
    pub fn process_by_pid(&self, pid: u32) -> Option<&Entity> {
        self.live_pids.get(&pid).and_then(|id| self.entities.get(id))
    }

    pub fn cgroup_by_path(&self, path: &str) -> Option<&Entity> {
        self.cgroup_paths.get(path).and_then(|id| self.entities.get(id))
    }

    fn follow(&self, id: EntityId, relation: Relation, outgoing: bool) -> Vec<EntityId> {
        let mut found = self.open_edges_of(id, relation, outgoing);
        found.sort_unstable();
        found
    }

    pub fn parent_of(&self, process: EntityId) -> Option<EntityId> {
        self.follow(process, Relation::ParentOf, false).into_iter().next()
    }

    pub fn children_of(&self, process: EntityId) -> Vec<EntityId> {
        self.follow(process, Relation::ParentOf, true)
    }

    pub fn ancestors(&self, process: EntityId, limit: usize) -> Vec<EntityId> {
        let mut chain = Vec::new();
        let mut seen = HashSet::from([process]);
        let mut current = process;
        while chain.len() < limit {
            let Some(parent) = self.parent_of(current) else { break };
            if !seen.insert(parent) {
                break;
            }
            chain.push(parent);
            current = parent;
        }
        chain
    }

    pub fn cgroup_of(&self, process: EntityId) -> Option<EntityId> {
        self.follow(process, Relation::MemberOf, true).into_iter().next()
    }

    pub fn members_of(&self, cgroup: EntityId) -> Vec<EntityId> {
        self.follow(cgroup, Relation::MemberOf, false)
    }

    pub fn subgroups_of(&self, cgroup: EntityId) -> Vec<EntityId> {
        self.follow(cgroup, Relation::SubgroupOf, false)
    }

    pub fn unit_of(&self, entity: EntityId) -> Option<EntityId> {
        let group = self.group_of(entity)?;
        self.follow(group, Relation::InUnit, true).into_iter().next()
    }

    pub fn container_of(&self, entity: EntityId) -> Option<EntityId> {
        let group = self.group_of(entity)?;
        self.follow(group, Relation::InContainer, true).into_iter().next()
    }

    fn group_of(&self, entity: EntityId) -> Option<EntityId> {
        match self.entities.get(&entity)?.kind() {
            EntityKind::Process => self.cgroup_of(entity),
            EntityKind::Cgroup => Some(entity),
            _ => None,
        }
    }

    pub fn sockets_of(&self, process: EntityId) -> Vec<EntityId> {
        self.follow(process, Relation::Owns, true)
    }

    pub fn owner_of(&self, socket: EntityId) -> Option<EntityId> {
        self.follow(socket, Relation::Owns, false).into_iter().next()
    }

    pub fn listeners_of(&self, process: EntityId) -> Vec<EntityId> {
        let mut listeners: Vec<EntityId> = self
            .sockets_of(process)
            .into_iter()
            .flat_map(|socket| self.follow(socket, Relation::ListensOn, true))
            .collect();
        listeners.sort_unstable();
        listeners.dedup();
        listeners
    }

    pub fn owners_of_listener(&self, listener: EntityId) -> Vec<EntityId> {
        let mut owners: Vec<EntityId> = self
            .follow(listener, Relation::ListensOn, false)
            .into_iter()
            .filter_map(|socket| self.owner_of(socket))
            .collect();
        owners.sort_unstable();
        owners.dedup();
        owners
    }

    pub fn holders_of(&self, target: EntityId) -> Vec<EntityId> {
        self.follow(target, Relation::Holds, false)
    }

    pub fn connections_of(&self, process: EntityId) -> Vec<Connection> {
        let mut connections = Vec::new();
        for socket in self.sockets_of(process) {
            for peer in self.follow(socket, Relation::ConnectedToPeer, true) {
                connections.push(Connection { socket, remote: Remote::Peer { peer } });
            }
            let mut partners = self.follow(socket, Relation::ConnectedTo, true);
            partners.extend(self.follow(socket, Relation::ConnectedTo, false));
            for other in partners {
                let owner = self.owner_of(other);
                connections
                    .push(Connection { socket, remote: Remote::Local { socket: other, owner } });
            }
        }
        connections
    }

    pub fn dependencies_of(&self, process: EntityId) -> Vec<EntityId> {
        let mut peers: Vec<EntityId> = self
            .connections_of(process)
            .into_iter()
            .filter_map(|connection| match connection.remote {
                Remote::Local { owner, .. } => owner.filter(|owner| *owner != process),
                Remote::Peer { .. } => None,
            })
            .collect();
        peers.sort_unstable();
        peers.dedup();
        peers
    }

    pub fn events_of(&self, id: EntityId) -> Vec<Event> {
        self.timeline
            .events()
            .filter(|event| event.entity == id || event.other == Some(id))
            .copied()
            .collect()
    }

    pub fn oldest_event(&self) -> Option<Timestamp> {
        self.timeline.oldest()
    }

    pub fn gaps(&self, now: Timestamp) -> Vec<Gap> {
        self.gaps_for(RelationSet::all(), now)
    }

    pub fn gaps_for(&self, relations: RelationSet, now: Timestamp) -> Vec<Gap> {
        let mut gaps = Vec::new();
        for source in Source::ALL {
            if !Relation::ALL
                .iter()
                .any(|relation| relation.source() == source && relations.contains(*relation))
            {
                continue;
            }
            let reason = match self.coverage.get(&source) {
                None => Some(UnknownReason::NeverScanned),
                Some(record) => match record.completeness {
                    Completeness::Unavailable { reason } => {
                        Some(UnknownReason::Unavailable { cause: reason })
                    }
                    Completeness::Partial { examined, total } => {
                        Some(UnknownReason::Partial { examined, total })
                    }
                    Completeness::Capped { examined } => Some(UnknownReason::Capped { examined }),
                    Completeness::Complete => {
                        let age = now.duration_since(record.at);
                        (age > self.settings.edge_ttl).then(|| UnknownReason::Stale {
                            age_ms: u64::try_from(age.as_millis()).unwrap_or(u64::MAX),
                        })
                    }
                },
            };
            if let Some(reason) = reason {
                gaps.push(Gap { source, reason });
            }
        }
        gaps
    }

    pub fn neighbors(&self, root: EntityId, query: &Neighborhood, now: Timestamp) -> Option<View> {
        self.entities.get(&root)?;
        let depth = query.depth.min(MAX_DEPTH);
        let max_nodes = query.max_nodes.clamp(1, MAX_NODES);
        let mut visited: HashSet<EntityId> = HashSet::from([root]);
        let mut nodes = vec![root];
        let mut edges: Vec<Edge> = Vec::new();
        let mut seen_edges = HashSet::new();
        let mut frontier = vec![root];
        let mut truncated = false;
        for _ in 0..depth {
            let mut next = Vec::new();
            frontier.sort_unstable();
            for id in &frontier {
                let mut links: Vec<Link> = self
                    .links
                    .get(id)
                    .into_iter()
                    .flatten()
                    .filter(|link| query.relations.contains(link.relation()))
                    .filter(|link| query.direction.allows(link.outgoing()))
                    .copied()
                    .collect();
                links
                    .sort_unstable_by_key(|link| (link.relation(), link.other(), !link.outgoing()));
                for link in links {
                    let key = link.key_from(*id);
                    let Some(data) = self.edges.get(&key) else { continue };
                    if !query.include_inactive && data.state != EdgeState::Open {
                        continue;
                    }
                    let other = link.other();
                    if !visited.contains(&other) {
                        if nodes.len() >= max_nodes {
                            truncated = true;
                            continue;
                        }
                        visited.insert(other);
                        nodes.push(other);
                        next.push(other);
                    }
                    if seen_edges.insert(key) {
                        edges.push(self.assemble(key, *data));
                    }
                }
            }
            frontier = next;
            if frontier.is_empty() {
                break;
            }
        }
        let mut inferred: Vec<InferredEdge> = if query.include_inferred {
            self.inferred
                .values()
                .filter(|edge| visited.contains(&edge.from) && visited.contains(&edge.to))
                .copied()
                .collect()
        } else {
            Vec::new()
        };
        inferred.sort_by(|left, right| right.score.total_cmp(&left.score));
        Some(View {
            root,
            nodes,
            edges,
            inferred,
            truncated,
            gaps: self.gaps_for(query.relations, now),
        })
    }

    pub fn path_between(
        &self,
        from: EntityId,
        to: EntityId,
        max_edges: usize,
    ) -> Option<Vec<EntityId>> {
        if !self.entities.contains_key(&from) || !self.entities.contains_key(&to) {
            return None;
        }
        if from == to {
            return Some(vec![from]);
        }
        let mut parents: std::collections::HashMap<EntityId, EntityId> =
            std::collections::HashMap::new();
        let mut queue = VecDeque::from([(from, 0_usize)]);
        let mut visited = HashSet::from([from]);
        while let Some((id, distance)) = queue.pop_front() {
            if distance >= max_edges {
                continue;
            }
            let mut neighbors: Vec<EntityId> = self
                .links
                .get(&id)
                .into_iter()
                .flatten()
                .filter(|link| {
                    self.edges
                        .get(&link.key_from(id))
                        .is_some_and(|data| data.state == EdgeState::Open)
                })
                .map(|link| link.other())
                .collect();
            neighbors.sort_unstable();
            for other in neighbors {
                if !visited.insert(other) {
                    continue;
                }
                parents.insert(other, id);
                if other == to {
                    let mut path = vec![to];
                    let mut current = to;
                    while let Some(parent) = parents.get(&current) {
                        path.push(*parent);
                        current = *parent;
                    }
                    path.reverse();
                    return Some(path);
                }
                queue.push_back((other, distance + 1));
            }
        }
        None
    }

    pub fn live_of_kind(&self, kind: EntityKind) -> impl Iterator<Item = &Entity> {
        self.entities.values().filter(move |entity| entity.is_live() && entity.kind() == kind)
    }

    pub fn key_of(&self, id: EntityId) -> Option<&EntityKey> {
        self.entities.get(&id).map(|entity| &entity.key)
    }
}
