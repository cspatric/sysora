use std::collections::HashMap;

use crate::event::{Event, Level, Transition};

pub(crate) const MAX_TRACKED: usize = 10_000;
const RESOLVED_KEEP_MS: u64 = 3_600_000;

#[derive(Clone, Copy, Debug)]
struct Tracked {
    level: Level,
    resolved: bool,
    updated_ms: u64,
    seen_ms: u64,
}

#[derive(Debug)]
pub(crate) struct Tracker {
    entries: HashMap<String, Tracked>,
    cap: usize,
    evicted: u64,
}

impl Tracker {
    pub(crate) fn new(cap: usize) -> Self {
        Self { entries: HashMap::new(), cap: cap.max(1), evicted: 0 }
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn evicted(&self) -> u64 {
        self.evicted
    }

    pub(crate) fn decide(&self, event: &Event) -> Option<Transition> {
        let Some(known) = self.entries.get(&event.key()) else {
            return Some(if event.resolved { Transition::Resolved } else { Transition::Opened });
        };
        if event.updated_ms < known.updated_ms {
            return None;
        }
        match (known.resolved, event.resolved) {
            (true, true) => None,
            (true, false) => Some(Transition::Opened),
            (false, true) => Some(Transition::Resolved),
            (false, false) => (event.level > known.level).then_some(Transition::Escalated),
        }
    }

    pub(crate) fn commit(&mut self, event: &Event, transition: Transition, now_ms: u64) {
        let key = event.key();
        if !self.entries.contains_key(&key) && self.entries.len() >= self.cap {
            self.make_room(now_ms);
        }
        let level = match (transition, self.entries.get(&key)) {
            (Transition::Resolved, Some(known)) => known.level.max(event.level),
            _ => event.level,
        };
        self.entries.insert(
            key,
            Tracked {
                level,
                resolved: transition.resolves(),
                updated_ms: event.updated_ms,
                seen_ms: now_ms,
            },
        );
    }

    fn make_room(&mut self, now_ms: u64) {
        self.entries.retain(|_, known| {
            !(known.resolved && now_ms.saturating_sub(known.seen_ms) >= RESOLVED_KEEP_MS)
        });
        if self.entries.len() < self.cap {
            return;
        }
        let oldest =
            self.entries.iter().min_by_key(|(_, known)| known.seen_ms).map(|(key, _)| key.clone());
        if let Some(key) = oldest {
            self.entries.remove(&key);
            self.evicted += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Tracker;
    use crate::event::{Event, Level, Transition};

    fn event(incident: &str, level: Level, resolved: bool, updated_ms: u64) -> Event {
        Event {
            tenant: "acme".to_owned(),
            host_id: "h_1".to_owned(),
            host_name: "web-1".to_owned(),
            incident_id: incident.to_owned(),
            domain: "cpu".to_owned(),
            level,
            resolved,
            opened_ms: 1_000,
            updated_ms,
            resolved_ms: resolved.then_some(updated_ms),
            summary: "cpu saturated".to_owned(),
        }
    }

    fn feed(tracker: &mut Tracker, event: &Event, now_ms: u64) -> Option<Transition> {
        let decision = tracker.decide(event);
        if let Some(transition) = decision {
            tracker.commit(event, transition, now_ms);
        }
        decision
    }

    #[test]
    fn an_incident_opens_once_escalates_once_and_resolves_once() {
        let mut tracker = Tracker::new(100);
        let opened = event("i1", Level::Warning, false, 2_000);
        assert_eq!(feed(&mut tracker, &opened, 2_000), Some(Transition::Opened));
        assert_eq!(feed(&mut tracker, &opened, 2_000), None);
        let again = event("i1", Level::Warning, false, 3_000);
        assert_eq!(feed(&mut tracker, &again, 3_000), None);
        let worse = event("i1", Level::Critical, false, 4_000);
        assert_eq!(feed(&mut tracker, &worse, 4_000), Some(Transition::Escalated));
        let softer = event("i1", Level::Warning, false, 5_000);
        assert_eq!(feed(&mut tracker, &softer, 5_000), None);
        let back = event("i1", Level::Critical, false, 6_000);
        assert_eq!(feed(&mut tracker, &back, 6_000), None);
        let resolved = event("i1", Level::Warning, true, 7_000);
        assert_eq!(feed(&mut tracker, &resolved, 7_000), Some(Transition::Resolved));
        assert_eq!(feed(&mut tracker, &resolved, 7_000), None);
    }

    #[test]
    fn a_reopened_incident_is_announced_again() {
        let mut tracker = Tracker::new(100);
        feed(&mut tracker, &event("i1", Level::Critical, false, 1_000), 1_000);
        feed(&mut tracker, &event("i1", Level::Critical, true, 2_000), 2_000);
        let reopened = event("i1", Level::Warning, false, 3_000);
        assert_eq!(feed(&mut tracker, &reopened, 3_000), Some(Transition::Opened));
        let worse = event("i1", Level::Critical, false, 4_000);
        assert_eq!(feed(&mut tracker, &worse, 4_000), Some(Transition::Escalated));
    }

    #[test]
    fn a_stale_update_never_reopens_or_regresses_an_incident() {
        let mut tracker = Tracker::new(100);
        feed(&mut tracker, &event("i1", Level::Warning, false, 1_000), 1_000);
        feed(&mut tracker, &event("i1", Level::Warning, true, 5_000), 5_000);
        let late = event("i1", Level::Critical, false, 3_000);
        assert_eq!(feed(&mut tracker, &late, 6_000), None);
        assert_eq!(tracker.len(), 1);
    }

    #[test]
    fn an_unseen_incident_that_arrives_resolved_still_announces_the_resolution() {
        let mut tracker = Tracker::new(100);
        let resolved = event("i9", Level::Warning, true, 2_000);
        assert_eq!(feed(&mut tracker, &resolved, 2_000), Some(Transition::Resolved));
        assert_eq!(feed(&mut tracker, &resolved, 2_000), None);
    }

    #[test]
    fn incidents_are_told_apart_by_tenant_host_and_id() {
        let mut tracker = Tracker::new(100);
        let first = event("i1", Level::Warning, false, 1_000);
        let mut other_host = first.clone();
        other_host.host_id = "h_2".to_owned();
        let mut other_tenant = first.clone();
        other_tenant.tenant = "globex".to_owned();
        for candidate in [&first, &other_host, &other_tenant] {
            assert_eq!(feed(&mut tracker, candidate, 1_000), Some(Transition::Opened));
        }
        assert_eq!(tracker.len(), 3);
    }

    #[test]
    fn the_table_is_bounded_and_prefers_dropping_old_resolved_incidents() {
        let mut tracker = Tracker::new(3);
        feed(&mut tracker, &event("a", Level::Warning, false, 1_000), 1_000);
        feed(&mut tracker, &event("b", Level::Warning, true, 1_000), 1_000);
        feed(&mut tracker, &event("c", Level::Warning, false, 1_000), 2_000);
        let four_hours = 4 * 3_600_000;
        feed(&mut tracker, &event("d", Level::Warning, false, four_hours), four_hours);
        assert_eq!(tracker.len(), 3);
        assert_eq!(tracker.evicted(), 0);
        assert_eq!(
            tracker.decide(&event("b", Level::Warning, false, four_hours + 1)),
            Some(Transition::Opened)
        );
    }

    #[test]
    fn when_nothing_can_be_pruned_the_oldest_entry_goes() {
        let mut tracker = Tracker::new(2);
        feed(&mut tracker, &event("a", Level::Warning, false, 1_000), 1_000);
        feed(&mut tracker, &event("b", Level::Warning, false, 1_000), 2_000);
        feed(&mut tracker, &event("c", Level::Warning, false, 1_000), 3_000);
        assert_eq!(tracker.len(), 2);
        assert_eq!(tracker.evicted(), 1);
        assert_eq!(
            tracker.decide(&event("a", Level::Warning, false, 1_000)),
            Some(Transition::Opened)
        );
        assert_eq!(tracker.decide(&event("c", Level::Warning, false, 1_000)), None);
    }
}
