use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use sysora_telemetry::Timestamp;

use crate::{EntityId, Relation};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Appeared,
    Ended,
    Evicted,
    Folded,
    EdgeOpened(Relation),
    EdgeClosed(Relation),
    EdgeExpired(Relation),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub at: Timestamp,
    pub entity: EntityId,
    pub other: Option<EntityId>,
    pub kind: EventKind,
}

#[derive(Clone, Debug)]
pub(crate) struct Timeline {
    events: VecDeque<Event>,
    capacity: usize,
    overwritten: u64,
}

impl Timeline {
    pub(crate) fn new(capacity: usize) -> Self {
        Self { events: VecDeque::with_capacity(capacity.min(1024)), capacity, overwritten: 0 }
    }

    pub(crate) fn push(&mut self, event: Event) {
        if self.capacity == 0 {
            self.overwritten += 1;
            return;
        }
        if self.events.len() >= self.capacity {
            self.events.pop_front();
            self.overwritten += 1;
        }
        self.events.push_back(event);
    }

    pub(crate) fn events(&self) -> impl Iterator<Item = &Event> {
        self.events.iter()
    }

    pub(crate) fn len(&self) -> usize {
        self.events.len()
    }

    pub(crate) const fn overwritten(&self) -> u64 {
        self.overwritten
    }

    pub(crate) fn oldest(&self) -> Option<Timestamp> {
        self.events.front().map(|event| event.at)
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::Timestamp;

    use super::{Event, EventKind, Timeline};
    use crate::EntityId;

    fn event(at: u64) -> Event {
        Event {
            at: Timestamp::from_unix_millis(at),
            entity: EntityId::new(at),
            other: None,
            kind: EventKind::Appeared,
        }
    }

    #[test]
    fn the_oldest_events_are_dropped_first_and_counted() {
        let mut timeline = Timeline::new(3);
        for at in 1..=5 {
            timeline.push(event(at));
        }
        assert_eq!(timeline.len(), 3);
        assert_eq!(timeline.overwritten(), 2);
        assert_eq!(timeline.oldest(), Some(Timestamp::from_unix_millis(3)));
        let kept: Vec<u64> = timeline.events().map(|event| event.entity.get()).collect();
        assert_eq!(kept, vec![3, 4, 5]);
    }

    #[test]
    fn a_zero_capacity_timeline_keeps_nothing() {
        let mut timeline = Timeline::new(0);
        timeline.push(event(1));
        assert_eq!(timeline.len(), 0);
        assert_eq!(timeline.overwritten(), 1);
    }
}
