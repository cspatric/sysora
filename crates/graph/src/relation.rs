use serde::{Deserialize, Serialize};
use sysora_telemetry::Timestamp;

use crate::{EntityId, Presence};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Relation {
    ParentOf,
    MemberOf,
    SubgroupOf,
    InUnit,
    InContainer,
    Owns,
    ListensOn,
    ConnectedTo,
    ConnectedToPeer,
    Holds,
    MountedOn,
}

impl Relation {
    pub const ALL: [Self; 11] = [
        Self::ParentOf,
        Self::MemberOf,
        Self::SubgroupOf,
        Self::InUnit,
        Self::InContainer,
        Self::Owns,
        Self::ListensOn,
        Self::ConnectedTo,
        Self::ConnectedToPeer,
        Self::Holds,
        Self::MountedOn,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ParentOf => "parent_of",
            Self::MemberOf => "member_of",
            Self::SubgroupOf => "subgroup_of",
            Self::InUnit => "in_unit",
            Self::InContainer => "in_container",
            Self::Owns => "owns",
            Self::ListensOn => "listens_on",
            Self::ConnectedTo => "connected_to",
            Self::ConnectedToPeer => "connected_to_peer",
            Self::Holds => "holds",
            Self::MountedOn => "mounted_on",
        }
    }

    pub const fn retention_rank(self) -> u8 {
        match self {
            Self::ConnectedToPeer => 0,
            Self::ConnectedTo => 1,
            Self::ListensOn => 2,
            Self::Owns => 3,
            Self::Holds => 4,
            Self::ParentOf => 5,
            Self::MemberOf => 6,
            Self::MountedOn => 7,
            Self::SubgroupOf => 8,
            Self::InUnit => 9,
            Self::InContainer => 10,
        }
    }

    pub const fn mask(self) -> u16 {
        1 << self as u8
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RelationSet(u16);

impl RelationSet {
    pub const fn all() -> Self {
        Self((1 << 11) - 1)
    }

    pub const fn none() -> Self {
        Self(0)
    }

    #[must_use]
    pub const fn with(self, relation: Relation) -> Self {
        Self(self.0 | relation.mask())
    }

    pub const fn contains(self, relation: Relation) -> bool {
        self.0 & relation.mask() != 0
    }
}

impl FromIterator<Relation> for RelationSet {
    fn from_iter<I: IntoIterator<Item = Relation>>(relations: I) -> Self {
        relations.into_iter().fold(Self::none(), Self::with)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeState {
    Open,
    Closed,
    Expired,
}

impl EdgeState {
    pub(crate) const fn retention_rank(self) -> u8 {
        match self {
            Self::Expired => 0,
            Self::Closed => 1,
            Self::Open => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Processes,
    Cgroups,
    Sockets,
    Descriptors,
    Mounts,
    Files,
}

impl Source {
    pub const ALL: [Self; 6] = [
        Self::Processes,
        Self::Cgroups,
        Self::Sockets,
        Self::Descriptors,
        Self::Mounts,
        Self::Files,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Processes => "processes",
            Self::Cgroups => "cgroups",
            Self::Sockets => "sockets",
            Self::Descriptors => "descriptors",
            Self::Mounts => "mounts",
            Self::Files => "files",
        }
    }
}

impl Relation {
    pub const fn source(self) -> Source {
        match self {
            Self::ParentOf | Self::MemberOf => Source::Processes,
            Self::SubgroupOf | Self::InUnit | Self::InContainer => Source::Cgroups,
            Self::Owns | Self::Holds => Source::Descriptors,
            Self::ListensOn | Self::ConnectedTo | Self::ConnectedToPeer => Source::Sockets,
            Self::MountedOn => Source::Mounts,
        }
    }
}

const ID_BITS: u32 = 48;
const ID_MASK: u64 = (1 << ID_BITS) - 1;
const RELATION_MASK: u64 = 0xf;
const OUTGOING_BIT: u64 = 1 << (ID_BITS + 4);

impl Relation {
    pub(crate) const fn from_index(index: u64) -> Self {
        match index {
            1 => Self::MemberOf,
            2 => Self::SubgroupOf,
            3 => Self::InUnit,
            4 => Self::InContainer,
            5 => Self::Owns,
            6 => Self::ListensOn,
            7 => Self::ConnectedTo,
            8 => Self::ConnectedToPeer,
            9 => Self::Holds,
            10 => Self::MountedOn,
            _ => Self::ParentOf,
        }
    }
}

pub(crate) const MAX_ENTITY_ID: u64 = ID_MASK;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct EdgeKey {
    head: u64,
    tail: u64,
}

impl EdgeKey {
    pub(crate) const fn new(from: EntityId, relation: Relation, to: EntityId) -> Self {
        Self { head: from.get() | ((relation as u64) << ID_BITS), tail: to.get() }
    }

    pub(crate) const fn from(self) -> EntityId {
        EntityId::new(self.head & ID_MASK)
    }

    pub(crate) const fn to(self) -> EntityId {
        EntityId::new(self.tail)
    }

    pub(crate) const fn relation(self) -> Relation {
        Relation::from_index((self.head >> ID_BITS) & RELATION_MASK)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EdgeData {
    pub(crate) state: EdgeState,
    pub(crate) source: Source,
    pub(crate) reopened: u8,
    pub(crate) first: u32,
    pub(crate) last: u32,
    pub(crate) since: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Edge {
    pub from: EntityId,
    pub to: EntityId,
    pub relation: Relation,
    pub state: EdgeState,
    pub source: Source,
    pub reopened: u8,
    pub first_seen: Timestamp,
    pub last_seen: Timestamp,
    pub since: Timestamp,
}

impl Edge {
    pub const fn is_open(&self) -> bool {
        matches!(self.state, EdgeState::Open)
    }

    pub fn presence_at(&self, at: Timestamp) -> Presence {
        if at < self.first_seen {
            return Presence::Unknown;
        }
        if self.reopened > 0 && at < self.since {
            return Presence::Unknown;
        }
        match self.state {
            EdgeState::Open => Presence::Present,
            EdgeState::Expired if at <= self.last_seen => Presence::Present,
            EdgeState::Expired => Presence::Unknown,
            EdgeState::Closed if at < self.since => Presence::Present,
            EdgeState::Closed => Presence::Absent,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Link(u64);

impl Link {
    pub(crate) const fn new(other: EntityId, relation: Relation, outgoing: bool) -> Self {
        let direction = if outgoing { OUTGOING_BIT } else { 0 };
        Self(other.get() | ((relation as u64) << ID_BITS) | direction)
    }

    pub(crate) const fn other(self) -> EntityId {
        EntityId::new(self.0 & ID_MASK)
    }

    pub(crate) const fn relation(self) -> Relation {
        Relation::from_index((self.0 >> ID_BITS) & RELATION_MASK)
    }

    pub(crate) const fn outgoing(self) -> bool {
        self.0 & OUTGOING_BIT != 0
    }

    pub(crate) const fn key_from(self, this: EntityId) -> EdgeKey {
        if self.outgoing() {
            EdgeKey::new(this, self.relation(), self.other())
        } else {
            EdgeKey::new(self.other(), self.relation(), this)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{EdgeKey, Link, Relation, RelationSet, Source};
    use crate::EntityId;

    #[test]
    fn every_relation_has_a_unique_mask_and_retention_rank() {
        let mut masks: Vec<u16> = Relation::ALL.iter().map(|relation| relation.mask()).collect();
        masks.sort_unstable();
        masks.dedup();
        assert_eq!(masks.len(), Relation::ALL.len());
        let mut ranks: Vec<u8> =
            Relation::ALL.iter().map(|relation| relation.retention_rank()).collect();
        ranks.sort_unstable();
        ranks.dedup();
        assert_eq!(ranks.len(), Relation::ALL.len());
    }

    #[test]
    fn every_relation_depends_on_one_source() {
        for relation in Relation::ALL {
            assert!(Source::ALL.contains(&relation.source()));
        }
        assert_eq!(Relation::Owns.source(), Source::Descriptors);
        assert_eq!(Relation::ListensOn.source(), Source::Sockets);
    }

    #[test]
    fn edge_keys_round_trip_their_parts() {
        for relation in Relation::ALL {
            let key = EdgeKey::new(EntityId::new(7), relation, EntityId::new(9_000_000_000));
            assert_eq!(key.from(), EntityId::new(7));
            assert_eq!(key.to(), EntityId::new(9_000_000_000));
            assert_eq!(key.relation(), relation);
        }
        let largest = EntityId::new(super::MAX_ENTITY_ID);
        let key = EdgeKey::new(largest, Relation::MountedOn, largest);
        assert_eq!(key.from(), largest);
        assert_eq!(key.relation(), Relation::MountedOn);
    }

    #[test]
    fn links_round_trip_their_parts_in_both_directions() {
        for relation in Relation::ALL {
            for outgoing in [true, false] {
                let link = Link::new(EntityId::new(123_456), relation, outgoing);
                assert_eq!(link.other(), EntityId::new(123_456));
                assert_eq!(link.relation(), relation);
                assert_eq!(link.outgoing(), outgoing);
                let this = EntityId::new(5);
                let key = link.key_from(this);
                if outgoing {
                    assert_eq!((key.from(), key.to()), (this, EntityId::new(123_456)));
                } else {
                    assert_eq!((key.from(), key.to()), (EntityId::new(123_456), this));
                }
            }
        }
    }

    #[test]
    fn the_packed_types_are_small() {
        assert_eq!(size_of::<EdgeKey>(), 16);
        assert_eq!(size_of::<Link>(), 8);
        assert_eq!(size_of::<super::EdgeData>(), 16);
    }

    #[test]
    fn the_full_set_contains_every_relation() {
        let all = RelationSet::all();
        assert!(Relation::ALL.iter().all(|relation| all.contains(*relation)));
    }

    #[test]
    fn a_set_built_from_relations_contains_only_those() {
        let set: RelationSet = [Relation::Owns, Relation::Holds].into_iter().collect();
        assert!(set.contains(Relation::Owns));
        assert!(set.contains(Relation::Holds));
        assert!(!set.contains(Relation::ParentOf));
        assert!(!RelationSet::none().contains(Relation::Owns));
    }
}
