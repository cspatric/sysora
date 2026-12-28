use serde::{Deserialize, Serialize};
use sysora_telemetry::Timestamp;

use crate::{Attributes, EntityKey, EntityKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EntityId(u64);

impl EntityId {
    pub(crate) const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Presence {
    Present,
    Absent,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Entity {
    pub id: EntityId,
    pub key: EntityKey,
    pub first_seen: Timestamp,
    pub last_seen: Timestamp,
    pub ended: Option<Timestamp>,
    pub attributes: Attributes,
    pub pinned: bool,
    pub folded_children: u32,
}

impl Entity {
    pub fn kind(&self) -> EntityKind {
        self.key.kind()
    }

    pub fn is_live(&self) -> bool {
        self.ended.is_none()
    }

    pub fn presence_at(&self, at: Timestamp) -> Presence {
        if at < self.first_seen {
            return Presence::Unknown;
        }
        match self.ended {
            Some(ended) if at >= ended => Presence::Absent,
            Some(_) => Presence::Present,
            None if at <= self.last_seen => Presence::Present,
            None => Presence::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::Timestamp;

    use super::{Entity, EntityId, Presence};
    use crate::{Attributes, EntityKey, ProcessKey};

    fn entity(first: u64, last: u64, ended: Option<u64>) -> Entity {
        Entity {
            id: EntityId::new(1),
            key: EntityKey::Process(ProcessKey::new(1, 1)),
            first_seen: Timestamp::from_unix_millis(first),
            last_seen: Timestamp::from_unix_millis(last),
            ended: ended.map(Timestamp::from_unix_millis),
            attributes: Attributes::new(),
            pinned: false,
            folded_children: 0,
        }
    }

    #[test]
    fn presence_is_unknown_before_the_first_observation() {
        let entity = entity(100, 200, None);
        assert_eq!(entity.presence_at(Timestamp::from_unix_millis(50)), Presence::Unknown);
    }

    #[test]
    fn presence_covers_the_observed_interval() {
        let entity = entity(100, 200, None);
        assert_eq!(entity.presence_at(Timestamp::from_unix_millis(100)), Presence::Present);
        assert_eq!(entity.presence_at(Timestamp::from_unix_millis(200)), Presence::Present);
    }

    #[test]
    fn a_live_entity_not_seen_recently_is_unknown_not_absent() {
        let entity = entity(100, 200, None);
        assert_eq!(entity.presence_at(Timestamp::from_unix_millis(900)), Presence::Unknown);
    }

    #[test]
    fn an_ended_entity_is_absent_from_its_end_on() {
        let entity = entity(100, 200, Some(250));
        assert_eq!(entity.presence_at(Timestamp::from_unix_millis(240)), Presence::Present);
        assert_eq!(entity.presence_at(Timestamp::from_unix_millis(250)), Presence::Absent);
        assert!(!entity.is_live());
    }
}
