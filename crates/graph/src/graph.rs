use std::collections::{HashMap, HashSet};
use std::mem::size_of;
use std::time::Duration;

use serde::Serialize;
use sysora_telemetry::Timestamp;

use crate::inferred::InferredKey;
use crate::relation::{EdgeData, EdgeKey, Link, MAX_ENTITY_ID};
use crate::timeline::{Event, EventKind, Timeline};
use crate::{
    Attribute, Completeness, Edge, EdgeState, Entity, EntityId, EntityKey, EntityKind,
    GraphSettings, InferredEdge, Relation, SettingsProblem, Source,
};

const ALLOCATION_OVERHEAD: usize = 16;
const EVICTION_TARGET_PERCENT: usize = 95;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct CoverageRecord {
    pub at: Timestamp,
    pub completeness: Completeness,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Counters {
    pub entities_evicted: u64,
    pub edges_evicted: u64,
    pub refused: u64,
    pub folded: u64,
    pub unresolved_parents: u64,
    pub unresolved_groups: u64,
    pub ambiguous_connections: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GraphStats {
    pub entities: usize,
    pub live_entities: usize,
    pub edges: usize,
    pub open_edges: usize,
    pub inferred_edges: usize,
    pub estimated_bytes: usize,
    pub byte_limit: usize,
    pub timeline_events: usize,
    pub timeline_overwritten: u64,
    pub live_by_kind: Vec<(EntityKind, usize)>,
    pub counters: Counters,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ensured {
    Existing(EntityId),
    Created(EntityId),
    Refused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinkOutcome {
    Opened,
    Reopened,
    Refreshed,
    Refused,
}

#[derive(Debug)]
pub struct Graph {
    pub(crate) settings: GraphSettings,
    pub(crate) salt: u64,
    next_id: u64,
    pub(crate) entities: HashMap<EntityId, Entity>,
    pub(crate) keys: HashMap<EntityKey, EntityId>,
    pub(crate) live_pids: HashMap<u32, EntityId>,
    pub(crate) cgroup_paths: HashMap<Box<str>, EntityId>,
    pub(crate) edges: HashMap<EdgeKey, EdgeData>,
    pub(crate) links: HashMap<EntityId, Vec<Link>>,
    pub(crate) inferred: HashMap<InferredKey, InferredEdge>,
    pub(crate) timeline: Timeline,
    pub(crate) coverage: HashMap<Source, CoverageRecord>,
    epoch: Option<Timestamp>,
    heap: usize,
    pub(crate) counters: Counters,
}

fn buckets(capacity: usize) -> usize {
    if capacity == 0 { 0 } else { (capacity * 8 / 7 + 1).next_power_of_two().max(4) }
}

fn table_bytes<K, V>(capacity: usize) -> usize {
    buckets(capacity) * (size_of::<(K, V)>() + 1)
}

fn grown(len: usize, capacity: usize, extra: usize) -> usize {
    if len + extra <= capacity { capacity } else { (len + extra).max(capacity * 2) }
}

fn entity_heap(entity: &Entity) -> usize {
    let strings = entity.attributes.len();
    let attribute_block = if strings == 0 { 0 } else { ALLOCATION_OVERHEAD };
    let key_block = if entity.key.heap_bytes() == 0 { 0 } else { ALLOCATION_OVERHEAD };
    let index = match &entity.key {
        EntityKey::Cgroup { .. } => {
            let path = entity.attributes.get(Attribute::Path).map_or(0, str::len);
            if path == 0 { 0 } else { path + size_of::<Box<str>>() + ALLOCATION_OVERHEAD }
        }
        _ => 0,
    };
    entity.attributes.heap_bytes()
        + strings * ALLOCATION_OVERHEAD
        + attribute_block
        + entity.key.heap_bytes()
        + key_block
        + index
}

const fn link_block(capacity: usize) -> usize {
    if capacity == 0 { 0 } else { capacity * size_of::<Link>() + ALLOCATION_OVERHEAD }
}

impl Graph {
    pub fn new(settings: GraphSettings, salt: u64) -> Result<Self, SettingsProblem> {
        settings.validate()?;
        let timeline = Timeline::new(settings.timeline_events);
        Ok(Self {
            settings,
            salt,
            next_id: 1,
            entities: HashMap::new(),
            keys: HashMap::new(),
            live_pids: HashMap::new(),
            cgroup_paths: HashMap::new(),
            edges: HashMap::new(),
            links: HashMap::new(),
            inferred: HashMap::new(),
            timeline,
            coverage: HashMap::new(),
            epoch: None,
            heap: 0,
            counters: Counters::default(),
        })
    }

    pub const fn settings(&self) -> &GraphSettings {
        &self.settings
    }

    pub fn timeline_bytes(&self) -> usize {
        self.settings.timeline_events * size_of::<Event>()
    }

    pub fn byte_limit(&self) -> usize {
        self.settings.max_bytes.saturating_sub(self.timeline_bytes())
    }

    fn tables_bytes(&self, entities: usize, edges: usize, links: usize) -> usize {
        table_bytes::<EntityId, Entity>(entities)
            + table_bytes::<EntityKey, EntityId>(entities)
            + table_bytes::<EntityId, Vec<Link>>(links)
            + table_bytes::<EdgeKey, EdgeData>(edges)
            + table_bytes::<u32, EntityId>(self.live_pids.capacity())
            + table_bytes::<Box<str>, EntityId>(self.cgroup_paths.capacity())
            + table_bytes::<InferredKey, InferredEdge>(self.inferred.capacity())
    }

    pub fn estimated_bytes(&self) -> usize {
        self.tables_bytes(self.entities.capacity(), self.edges.capacity(), self.links.capacity())
            + self.heap
            + self.timeline_bytes()
    }

    fn projected_bytes(&self, entities: usize, edges: usize) -> usize {
        let links = grown(self.links.len(), self.links.capacity(), entities);
        self.tables_bytes(
            grown(self.entities.len(), self.entities.capacity(), entities),
            grown(self.edges.len(), self.edges.capacity(), edges),
            links,
        ) + self.heap
            + self.timeline_bytes()
    }

    pub fn recomputed_bytes(&self) -> usize {
        let heap: usize = self.entities.values().map(entity_heap).sum::<usize>()
            + self.links.values().map(|links| link_block(links.capacity())).sum::<usize>();
        self.tables_bytes(self.entities.capacity(), self.edges.capacity(), self.links.capacity())
            + heap
            + self.timeline_bytes()
    }

    pub fn get(&self, id: EntityId) -> Option<&Entity> {
        self.entities.get(&id)
    }

    pub fn find(&self, key: &EntityKey) -> Option<&Entity> {
        self.keys.get(key).and_then(|id| self.entities.get(id))
    }

    pub fn entities(&self) -> impl Iterator<Item = &Entity> {
        self.entities.values()
    }

    pub fn edges(&self) -> impl Iterator<Item = Edge> + '_ {
        self.edges.iter().map(|(key, data)| self.assemble(*key, *data))
    }

    pub(crate) fn assemble(&self, key: EdgeKey, data: EdgeData) -> Edge {
        Edge {
            from: key.from(),
            to: key.to(),
            relation: key.relation(),
            state: data.state,
            source: data.source,
            reopened: data.reopened,
            first_seen: self.unpack(data.first),
            last_seen: self.unpack(data.last),
            since: self.unpack(data.since),
        }
    }

    pub(crate) fn pack(&mut self, at: Timestamp) -> u32 {
        let epoch = *self.epoch.get_or_insert(at);
        let seconds = at.duration_since(epoch).as_secs();
        u32::try_from(seconds).unwrap_or(u32::MAX)
    }

    pub(crate) fn unpack(&self, packed: u32) -> Timestamp {
        let epoch = self.epoch.unwrap_or(Timestamp::EPOCH);
        epoch.saturating_add(Duration::from_secs(u64::from(packed)))
    }

    fn ttl_seconds(&self) -> u32 {
        u32::try_from(self.settings.edge_ttl.as_secs()).unwrap_or(u32::MAX)
    }

    fn retention_seconds(&self) -> u32 {
        u32::try_from(self.settings.ended_retention.as_secs()).unwrap_or(u32::MAX)
    }

    pub fn inferred_edges(&self) -> impl Iterator<Item = &InferredEdge> {
        self.inferred.values()
    }

    pub fn coverage(&self, source: Source) -> Option<CoverageRecord> {
        self.coverage.get(&source).copied()
    }

    pub const fn counters(&self) -> Counters {
        self.counters
    }

    pub fn stats(&self) -> GraphStats {
        let mut live_by_kind: Vec<(EntityKind, usize)> =
            EntityKind::ALL.iter().map(|kind| (*kind, 0)).collect();
        let mut live = 0;
        for entity in self.entities.values().filter(|entity| entity.is_live()) {
            live += 1;
            if let Some(slot) = live_by_kind.iter_mut().find(|(kind, _)| *kind == entity.kind()) {
                slot.1 += 1;
            }
        }
        GraphStats {
            entities: self.entities.len(),
            live_entities: live,
            edges: self.edges.len(),
            open_edges: self.edges.values().filter(|data| data.state == EdgeState::Open).count(),
            inferred_edges: self.inferred.len(),
            estimated_bytes: self.estimated_bytes(),
            byte_limit: self.settings.max_bytes,
            timeline_events: self.timeline.len(),
            timeline_overwritten: self.timeline.overwritten(),
            live_by_kind,
            counters: self.counters,
        }
    }

    pub fn set_pinned(&mut self, id: EntityId, pinned: bool) {
        if let Some(entity) = self.entities.get_mut(&id) {
            entity.pinned = pinned;
        }
    }

    pub(crate) fn note_coverage(
        &mut self,
        source: Source,
        at: Timestamp,
        completeness: Completeness,
    ) {
        self.coverage.insert(source, CoverageRecord { at, completeness });
    }

    pub(crate) fn record(
        &mut self,
        at: Timestamp,
        entity: EntityId,
        other: Option<EntityId>,
        kind: EventKind,
    ) {
        self.timeline.push(Event { at, entity, other, kind });
    }

    pub(crate) fn ensure(&mut self, key: &EntityKey, at: Timestamp) -> Ensured {
        if let Some(id) = self.keys.get(key).copied()
            && let Some(entity) = self.entities.get_mut(&id)
            && entity.ended.is_none()
        {
            if at > entity.last_seen {
                entity.last_seen = at;
            }
            return Ensured::Existing(id);
        }
        if self.next_id > MAX_ENTITY_ID {
            self.counters.refused += 1;
            return Ensured::Refused;
        }
        if !self.has_room_for_entity(key, at) {
            self.counters.refused += 1;
            return Ensured::Refused;
        }
        let id = EntityId::new(self.next_id);
        self.next_id += 1;
        let entity = Entity {
            id,
            key: key.clone(),
            first_seen: at,
            last_seen: at,
            ended: None,
            attributes: crate::Attributes::new(),
            pinned: false,
            folded_children: 0,
        };
        self.heap += entity_heap(&entity);
        if let EntityKey::Process(process) = key {
            self.live_pids.insert(process.pid, id);
        }
        self.keys.insert(key.clone(), id);
        self.entities.insert(id, entity);
        self.pack(at);
        self.record(at, id, None, EventKind::Appeared);
        Ensured::Created(id)
    }

    fn has_room_for_entity(&mut self, key: &EntityKey, at: Timestamp) -> bool {
        let reserve = key.heap_bytes() + 2 * ALLOCATION_OVERHEAD;
        let over = |graph: &Self| {
            graph.entities.len() >= graph.settings.max_entities
                || graph.projected_bytes(1, 0) + reserve > graph.settings.max_bytes
        };
        if !over(self) {
            return true;
        }
        let target_len = self.settings.max_entities * EVICTION_TARGET_PERCENT / 100;
        let target_bytes = self.settings.max_bytes * EVICTION_TARGET_PERCENT / 100;
        self.evict_entities(target_len.saturating_sub(1), target_bytes.saturating_sub(reserve), at);
        !over(self)
    }

    fn has_room_for_edge(&mut self) -> bool {
        let over = |graph: &Self| {
            graph.edges.len() >= graph.settings.max_edges
                || graph.projected_bytes(0, 1) + 2 * size_of::<Link>() + ALLOCATION_OVERHEAD
                    > graph.settings.max_bytes
        };
        if !over(self) {
            return true;
        }
        let target_len = self.settings.max_edges * EVICTION_TARGET_PERCENT / 100;
        let target_bytes = self.settings.max_bytes * EVICTION_TARGET_PERCENT / 100;
        self.evict_edges(target_len.saturating_sub(1), target_bytes);
        !over(self)
    }

    pub(crate) fn touch(&mut self, id: EntityId, at: Timestamp) {
        if let Some(entity) = self.entities.get_mut(&id)
            && at > entity.last_seen
        {
            entity.last_seen = at;
        }
    }

    pub(crate) fn set_attribute(&mut self, id: EntityId, attribute: Attribute, value: &str) {
        let Some(entity) = self.entities.get_mut(&id) else { return };
        let before = entity_heap(entity);
        if !entity.attributes.set(attribute, value) {
            return;
        }
        let after = entity_heap(entity);
        self.heap = (self.heap + after).saturating_sub(before);
    }

    pub(crate) fn index_cgroup_path(&mut self, id: EntityId, path: &str, at: Timestamp) {
        if let Some(previous) = self.cgroup_paths.get(path).copied()
            && previous != id
        {
            self.end_entity(previous, at);
        }
        self.set_attribute(id, Attribute::Path, path);
        self.cgroup_paths.insert(path.into(), id);
    }

    pub(crate) fn end_entity(&mut self, id: EntityId, at: Timestamp) -> bool {
        let Some(entity) = self.entities.get_mut(&id) else { return false };
        if entity.ended.is_some() {
            return false;
        }
        entity.ended = Some(at);
        match &entity.key {
            EntityKey::Process(process) => {
                if self.live_pids.get(&process.pid) == Some(&id) {
                    self.live_pids.remove(&process.pid);
                }
            }
            EntityKey::Cgroup { .. } => {
                if let Some(path) = entity.attributes.get(Attribute::Path)
                    && self.cgroup_paths.get(path) == Some(&id)
                {
                    self.cgroup_paths.remove(path);
                }
            }
            _ => {}
        }
        self.record(at, id, None, EventKind::Ended);
        let incident: Vec<EdgeKey> = self
            .links
            .get(&id)
            .map(|links| links.iter().map(|link| link.key_from(id)).collect())
            .unwrap_or_default();
        for key in incident {
            self.close_edge(key, at);
        }
        true
    }

    pub(crate) fn close_edge(&mut self, key: EdgeKey, at: Timestamp) -> bool {
        let now = self.pack(at);
        let Some(data) = self.edges.get_mut(&key) else { return false };
        if data.state != EdgeState::Open {
            return false;
        }
        data.state = EdgeState::Closed;
        data.since = now;
        self.record(at, key.from(), Some(key.to()), EventKind::EdgeClosed(key.relation()));
        true
    }

    pub(crate) fn link(
        &mut self,
        from: EntityId,
        relation: Relation,
        to: EntityId,
        source: Source,
        at: Timestamp,
    ) -> LinkOutcome {
        let live =
            |graph: &Self, id: EntityId| graph.entities.get(&id).is_some_and(Entity::is_live);
        if from == to || !live(self, from) || !live(self, to) {
            return LinkOutcome::Refused;
        }
        let now = self.pack(at);
        let key = EdgeKey::new(from, relation, to);
        if let Some(data) = self.edges.get_mut(&key) {
            data.last = data.last.max(now);
            if data.state == EdgeState::Open {
                return LinkOutcome::Refreshed;
            }
            data.state = EdgeState::Open;
            data.since = now;
            data.reopened = data.reopened.saturating_add(1);
            self.record(at, from, Some(to), EventKind::EdgeOpened(relation));
            return LinkOutcome::Reopened;
        }
        if !self.has_room_for_edge() {
            self.counters.refused += 1;
            return LinkOutcome::Refused;
        }
        self.edges.insert(
            key,
            EdgeData {
                state: EdgeState::Open,
                source,
                reopened: 0,
                first: now,
                last: now,
                since: now,
            },
        );
        self.push_link(from, Link::new(to, relation, true));
        self.push_link(to, Link::new(from, relation, false));
        self.record(at, from, Some(to), EventKind::EdgeOpened(relation));
        LinkOutcome::Opened
    }

    fn push_link(&mut self, id: EntityId, link: Link) {
        let list = self.links.entry(id).or_default();
        let before = link_block(list.capacity());
        list.push(link);
        let after = link_block(list.capacity());
        self.heap = (self.heap + after).saturating_sub(before);
    }

    pub(crate) fn open_edges_of(
        &self,
        id: EntityId,
        relation: Relation,
        outgoing: bool,
    ) -> Vec<EntityId> {
        self.links
            .get(&id)
            .into_iter()
            .flatten()
            .filter(|link| link.relation() == relation && link.outgoing() == outgoing)
            .filter(|link| {
                self.edges.get(&link.key_from(id)).is_some_and(|data| data.state == EdgeState::Open)
            })
            .map(|link| link.other())
            .collect()
    }

    pub(crate) fn close_edges_except(
        &mut self,
        id: EntityId,
        relation: Relation,
        outgoing: bool,
        keep: &HashSet<EntityId>,
        at: Timestamp,
    ) -> u32 {
        let mut closed = 0;
        for other in self.open_edges_of(id, relation, outgoing) {
            if keep.contains(&other) {
                continue;
            }
            let key = if outgoing {
                EdgeKey::new(id, relation, other)
            } else {
                EdgeKey::new(other, relation, id)
            };
            if self.close_edge(key, at) {
                closed += 1;
            }
        }
        closed
    }

    pub(crate) fn remove_entities(&mut self, ids: &[EntityId], at: Timestamp, evicted: bool) {
        let removed: HashSet<EntityId> = ids.iter().copied().collect();
        let mut touched: HashSet<EntityId> = HashSet::new();
        for id in ids {
            let Some(entity) = self.entities.remove(id) else { continue };
            self.heap = self.heap.saturating_sub(entity_heap(&entity));
            if self.keys.get(&entity.key) == Some(id) {
                self.keys.remove(&entity.key);
            }
            match &entity.key {
                EntityKey::Process(process) => {
                    if self.live_pids.get(&process.pid) == Some(id) {
                        self.live_pids.remove(&process.pid);
                    }
                }
                EntityKey::Cgroup { .. } => {
                    if let Some(path) = entity.attributes.get(Attribute::Path)
                        && self.cgroup_paths.get(path) == Some(id)
                    {
                        self.cgroup_paths.remove(path);
                    }
                }
                _ => {}
            }
            if let Some(list) = self.links.remove(id) {
                self.heap = self.heap.saturating_sub(link_block(list.capacity()));
                for link in list {
                    self.edges.remove(&link.key_from(*id));
                    if !removed.contains(&link.other()) {
                        touched.insert(link.other());
                    }
                }
            }
            if evicted {
                self.record(at, *id, None, EventKind::Evicted);
            }
        }
        for other in touched {
            if let Some(list) = self.links.get_mut(&other) {
                list.retain(|link| !removed.contains(&link.other()));
            }
        }
        self.inferred.retain(|key, _| !removed.contains(&key.0) && !removed.contains(&key.1));
    }

    pub(crate) fn remove_edges(&mut self, keys: &[EdgeKey]) {
        let removed: HashSet<EdgeKey> = keys.iter().copied().collect();
        let mut touched: HashSet<EntityId> = HashSet::new();
        for key in keys {
            if self.edges.remove(key).is_some() {
                touched.insert(key.from());
                touched.insert(key.to());
            }
        }
        for id in touched {
            if let Some(list) = self.links.get_mut(&id) {
                list.retain(|link| !removed.contains(&link.key_from(id)));
            }
        }
    }

    fn evict_entities(&mut self, target_len: usize, target_bytes: usize, at: Timestamp) {
        let mut candidates: Vec<(u8, u8, Timestamp, EntityId)> = self
            .entities
            .values()
            .filter(|entity| !entity.pinned)
            .map(|entity| {
                (
                    u8::from(entity.is_live()),
                    entity.kind().retention_rank(),
                    entity.last_seen,
                    entity.id,
                )
            })
            .collect();
        candidates.sort_unstable();
        let per_entity = self.entity_share();
        let mut length = self.entities.len();
        let mut bytes = self.estimated_bytes();
        let mut chosen = Vec::new();
        for (_, _, _, id) in candidates {
            if length <= target_len && bytes <= target_bytes {
                break;
            }
            let heap = self.entities.get(&id).map_or(0, entity_heap);
            chosen.push(id);
            length -= 1;
            bytes = bytes.saturating_sub(heap + per_entity);
        }
        self.counters.entities_evicted += u64::try_from(chosen.len()).unwrap_or(u64::MAX);
        self.remove_entities(&chosen, at, true);
        self.shrink_if_sparse();
    }

    fn entity_share(&self) -> usize {
        let items = self.entities.len().max(1);
        (table_bytes::<EntityId, Entity>(self.entities.capacity())
            + table_bytes::<EntityKey, EntityId>(self.entities.capacity())
            + table_bytes::<EntityId, Vec<Link>>(self.links.capacity()))
            / items
    }

    fn evict_edges(&mut self, target_len: usize, target_bytes: usize) {
        let mut candidates: Vec<(u8, u8, u32, EdgeKey)> = self
            .edges
            .iter()
            .map(|(key, data)| {
                (data.state.retention_rank(), key.relation().retention_rank(), data.last, *key)
            })
            .collect();
        candidates.sort_unstable();
        let per_edge = table_bytes::<EdgeKey, EdgeData>(self.edges.capacity())
            / self.edges.len().max(1)
            + 2 * size_of::<Link>();
        let mut length = self.edges.len();
        let mut bytes = self.estimated_bytes();
        let mut chosen = Vec::new();
        for (_, _, _, key) in candidates {
            if length <= target_len && bytes <= target_bytes {
                break;
            }
            chosen.push(key);
            length -= 1;
            bytes = bytes.saturating_sub(per_edge);
        }
        self.counters.edges_evicted += u64::try_from(chosen.len()).unwrap_or(u64::MAX);
        self.remove_edges(&chosen);
        self.shrink_if_sparse();
    }

    fn shrink_if_sparse(&mut self) {
        let sparse = |len: usize, capacity: usize| capacity > 64 && len * 4 < capacity;
        if sparse(self.entities.len(), self.entities.capacity()) {
            self.entities.shrink_to(self.entities.len() * 2);
            self.keys.shrink_to(self.keys.len() * 2);
        }
        if sparse(self.links.len(), self.links.capacity()) {
            self.links.shrink_to(self.links.len() * 2);
        }
        if sparse(self.edges.len(), self.edges.capacity()) {
            self.edges.shrink_to(self.edges.len() * 2);
        }
        if sparse(self.live_pids.len(), self.live_pids.capacity()) {
            self.live_pids.shrink_to(self.live_pids.len() * 2);
        }
    }

    pub fn maintain(&mut self, at: Timestamp) {
        let now = self.pack(at);
        let ttl = self.ttl_seconds();
        let retention = self.retention_seconds();
        let mut expired = Vec::new();
        let mut stale = Vec::new();
        for (key, data) in &mut self.edges {
            match data.state {
                EdgeState::Open if now.saturating_sub(data.last) > ttl => {
                    data.state = EdgeState::Expired;
                    data.since = now;
                    expired.push(*key);
                }
                EdgeState::Closed | EdgeState::Expired
                    if now.saturating_sub(data.since) >= retention =>
                {
                    stale.push(*key);
                }
                _ => {}
            }
        }
        for key in expired {
            self.record(at, key.from(), Some(key.to()), EventKind::EdgeExpired(key.relation()));
        }
        self.remove_edges(&stale);
        let keep_for = self.settings.ended_retention;
        let gone: Vec<EntityId> = self
            .entities
            .values()
            .filter(|entity| !entity.pinned)
            .filter(|entity| entity.ended.is_some_and(|ended| at.duration_since(ended) >= keep_for))
            .map(|entity| entity.id)
            .collect();
        self.remove_entities(&gone, at, false);
        self.shrink_if_sparse();
    }

    pub fn propose_inferred(&mut self, edge: InferredEdge, at: Timestamp) -> bool {
        let live =
            |graph: &Self, id: EntityId| graph.entities.get(&id).is_some_and(Entity::is_live);
        if edge.from == edge.to
            || !edge.score.is_finite()
            || !(0.0..=1.0).contains(&edge.score)
            || !live(self, edge.from)
            || !live(self, edge.to)
        {
            return false;
        }
        let key = edge.key();
        if let Some(existing) = self.inferred.get_mut(&key) {
            let proposed_at = existing.proposed_at;
            *existing = InferredEdge { proposed_at, refreshed_at: at, ..edge };
            return true;
        }
        if self.inferred.len() >= self.settings.max_inferred_edges {
            let weakest = self
                .inferred
                .iter()
                .min_by(|left, right| left.1.score.total_cmp(&right.1.score))
                .map(|(key, existing)| (*key, existing.score));
            match weakest {
                Some((weakest_key, score)) if score < edge.score => {
                    self.inferred.remove(&weakest_key);
                }
                _ => return false,
            }
        }
        self.inferred.insert(key, InferredEdge { proposed_at: at, refreshed_at: at, ..edge });
        true
    }

    pub fn retire_inferred(&mut self, older_than: Timestamp) -> usize {
        let before = self.inferred.len();
        self.inferred.retain(|_, edge| edge.refreshed_at >= older_than);
        before - self.inferred.len()
    }
}
