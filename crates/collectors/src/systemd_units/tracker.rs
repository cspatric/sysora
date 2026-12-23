use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

use sysora_dbus::systemd::{ServiceState, UnitEntry};

const HISTORY_LEN: usize = 32;

#[derive(Debug, Default)]
struct Tracked {
    history: VecDeque<(u64, u64)>,
    active_enter_micros: Option<u64>,
}

impl Tracked {
    fn push(&mut self, at_millis: u64, restarts: u64) {
        let reset = self.history.back().is_some_and(|(last_at, last_restarts)| {
            at_millis < *last_at || restarts < *last_restarts
        });
        if reset {
            self.history.clear();
        }
        if self.history.len() == HISTORY_LEN {
            self.history.pop_front();
        }
        self.history.push_back((at_millis, restarts));
    }

    fn increase(&self, now_millis: u64, window: Duration) -> Option<u64> {
        let floor = now_millis.saturating_sub(millis(window));
        let mut inside = self.history.iter().filter(|(at, _)| *at >= floor);
        let first = inside.next()?;
        inside.next()?;
        let last = self.history.back()?;
        Some(last.1.saturating_sub(first.1))
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Choice {
    pub(crate) indices: Vec<usize>,
    pub(crate) priority_left_out: usize,
    pub(crate) untracked: usize,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Summary {
    pub(crate) tracked: usize,
    pub(crate) with_restarts: usize,
    pub(crate) measured: usize,
    pub(crate) flapping: Vec<String>,
    pub(crate) restarts_in_window: u64,
    pub(crate) started_recently: usize,
}

#[derive(Debug)]
pub(crate) struct Tracker {
    tracked: BTreeMap<String, Tracked>,
    cursor: Option<String>,
    capacity: usize,
}

fn is_service(entry: &UnitEntry) -> bool {
    entry.name.ends_with(".service") && entry.load_state == "loaded"
}

fn is_priority(entry: &UnitEntry) -> bool {
    entry.active_state == "failed"
        || entry.active_state == "activating"
        || entry.sub_state == "auto-restart"
}

impl Tracker {
    pub(crate) fn new(capacity: usize) -> Self {
        Self { tracked: BTreeMap::new(), cursor: None, capacity }
    }

    pub(crate) fn len(&self) -> usize {
        self.tracked.len()
    }

    pub(crate) fn forget_unlisted(&mut self, entries: &[UnitEntry]) {
        let listed: BTreeSet<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        self.tracked.retain(|name, _| listed.contains(name.as_str()));
    }

    pub(crate) fn choose(&mut self, entries: &[UnitEntry], budget: usize) -> Choice {
        let mut choice = Choice::default();
        let mut rest = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            if !is_service(entry) {
                continue;
            }
            if !is_priority(entry) {
                rest.push(index);
            } else if choice.indices.len() < budget {
                choice.indices.push(index);
            } else {
                choice.priority_left_out += 1;
            }
        }
        rest.sort_by(|left, right| entries[*left].name.cmp(&entries[*right].name));
        let start = self.cursor.as_deref().map_or(0, |cursor| {
            rest.partition_point(|index| entries[*index].name.as_str() <= cursor)
        });
        let initial_free = self.capacity.saturating_sub(self.tracked.len());
        let not_tracked =
            rest.iter().filter(|index| !self.tracked.contains_key(&entries[**index].name)).count();
        choice.untracked = not_tracked.saturating_sub(initial_free);
        let mut free = initial_free;
        for step in 0..rest.len() {
            if choice.indices.len() >= budget {
                break;
            }
            let index = rest[(start + step) % rest.len()];
            if !self.tracked.contains_key(&entries[index].name) {
                if free == 0 {
                    continue;
                }
                free -= 1;
            }
            choice.indices.push(index);
            self.cursor = Some(entries[index].name.clone());
        }
        choice
    }

    pub(crate) fn record(&mut self, name: &str, at_millis: u64, state: &ServiceState) -> bool {
        if state.restarts.is_none() && state.active_enter_micros.is_none() {
            return true;
        }
        if !self.tracked.contains_key(name) {
            if self.tracked.len() >= self.capacity {
                return false;
            }
            self.tracked.insert(name.to_owned(), Tracked::default());
        }
        let Some(track) = self.tracked.get_mut(name) else { return false };
        if let Some(restarts) = state.restarts {
            track.push(at_millis, restarts);
        }
        if state.active_enter_micros.is_some() {
            track.active_enter_micros = state.active_enter_micros;
        }
        true
    }

    pub(crate) fn restarts(&self, name: &str) -> Option<u64> {
        self.tracked.get(name)?.history.back().map(|entry| entry.1)
    }

    pub(crate) fn active_enter_micros(&self, name: &str) -> Option<u64> {
        self.tracked.get(name)?.active_enter_micros
    }

    pub(crate) fn increase(&self, name: &str, now_millis: u64, window: Duration) -> Option<u64> {
        self.tracked.get(name)?.increase(now_millis, window)
    }

    pub(crate) fn summary(
        &self,
        now_millis: u64,
        wall_micros: u64,
        window: Duration,
        threshold: u32,
    ) -> Summary {
        let window_micros = millis(window).saturating_mul(1_000);
        let mut summary = Summary::default();
        for (name, track) in &self.tracked {
            summary.tracked += 1;
            let recent = track.active_enter_micros.is_some_and(|entered| {
                entered > 0 && wall_micros >= entered && wall_micros - entered <= window_micros
            });
            if recent {
                summary.started_recently += 1;
            }
            if track.history.is_empty() {
                continue;
            }
            summary.with_restarts += 1;
            let Some(increase) = track.increase(now_millis, window) else { continue };
            summary.measured += 1;
            summary.restarts_in_window += increase;
            if increase >= u64::from(threshold) {
                summary.flapping.push(name.clone());
            }
        }
        summary
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sysora_dbus::systemd::{ServiceState, UnitEntry};

    use super::Tracker;

    fn entry(name: &str, active: &str, sub: &str) -> UnitEntry {
        UnitEntry {
            name: name.to_owned(),
            load_state: "loaded".to_owned(),
            active_state: active.to_owned(),
            sub_state: sub.to_owned(),
            object_path: "/x".to_owned(),
        }
    }

    fn restarts(count: u64) -> ServiceState {
        ServiceState { restarts: Some(count), ..ServiceState::default() }
    }

    const WINDOW: Duration = Duration::from_secs(600);

    #[test]
    fn a_unit_that_restarted_often_inside_the_window_is_flapping() {
        let mut tracker = Tracker::new(10);
        for (at, count) in [(0, 2), (60_000, 3), (120_000, 5)] {
            assert!(tracker.record("a.service", at, &restarts(count)));
        }
        let summary = tracker.summary(120_000, 0, WINDOW, 3);
        assert_eq!(summary.flapping, ["a.service"]);
        assert_eq!(summary.restarts_in_window, 3);
        assert_eq!(summary.with_restarts, 1);
        assert_eq!(summary.measured, 1);
        assert_eq!(tracker.restarts("a.service"), Some(5));
        assert_eq!(tracker.increase("a.service", 120_000, WINDOW), Some(3));
    }

    #[test]
    fn a_unit_seen_once_has_no_known_increase() {
        let mut tracker = Tracker::new(10);
        tracker.record("a.service", 0, &restarts(500));
        let summary = tracker.summary(1_000, 0, WINDOW, 2);
        assert_eq!(summary.flapping, Vec::<String>::new());
        assert_eq!(summary.restarts_in_window, 0);
        assert_eq!(summary.with_restarts, 1);
        assert_eq!(summary.measured, 0);
        assert_eq!(tracker.increase("a.service", 1_000, WINDOW), None);
    }

    #[test]
    fn restarts_older_than_the_window_do_not_count() {
        let mut tracker = Tracker::new(10);
        for (at, count) in [(0, 0), (10_000, 4), (1_000_000, 4), (1_060_000, 4)] {
            tracker.record("a.service", at, &restarts(count));
        }
        let summary = tracker.summary(1_060_000, 0, WINDOW, 3);
        assert_eq!(summary.flapping, Vec::<String>::new());
        assert_eq!(summary.restarts_in_window, 0);
        assert_eq!(summary.measured, 1);
    }

    #[test]
    fn a_counter_that_goes_down_starts_a_new_history() {
        let mut tracker = Tracker::new(10);
        for (at, count) in [(0, 10), (1_000, 11), (2_000, 0), (3_000, 1)] {
            tracker.record("a.service", at, &restarts(count));
        }
        assert_eq!(tracker.increase("a.service", 3_000, WINDOW), Some(1));
        assert_eq!(tracker.restarts("a.service"), Some(1));
    }

    #[test]
    fn a_timeline_that_goes_back_starts_a_new_history() {
        let mut tracker = Tracker::new(10);
        tracker.record("a.service", 50_000, &restarts(1));
        tracker.record("a.service", 10_000, &restarts(2));
        assert_eq!(tracker.increase("a.service", 10_000, WINDOW), None);
    }

    #[test]
    fn the_history_of_one_unit_is_bounded() {
        let mut tracker = Tracker::new(10);
        for step in 0..500_u64 {
            tracker.record("a.service", step * 1_000, &restarts(step));
        }
        assert_eq!(tracker.restarts("a.service"), Some(499));
        let summary = tracker.summary(499_000, 0, Duration::from_secs(100_000), 2);
        assert!(summary.restarts_in_window <= 31);
    }

    #[test]
    fn units_that_entered_the_active_state_recently_are_counted() {
        let mut tracker = Tracker::new(10);
        let state =
            |micros| ServiceState { active_enter_micros: Some(micros), ..ServiceState::default() };
        tracker.record("new.service", 0, &state(990_000_000));
        tracker.record("old.service", 0, &state(100_000_000));
        tracker.record("never.service", 0, &state(0));
        tracker.record("future.service", 0, &state(2_000_000_000));
        let summary = tracker.summary(0, 1_000_000_000, WINDOW, 3);
        assert_eq!(summary.started_recently, 1);
        assert_eq!(summary.tracked, 4);
        assert_eq!(summary.with_restarts, 0);
    }

    #[test]
    fn the_tracked_set_never_grows_past_its_capacity() {
        let mut tracker = Tracker::new(2);
        assert!(tracker.record("a.service", 0, &restarts(1)));
        assert!(tracker.record("b.service", 0, &restarts(1)));
        assert!(!tracker.record("c.service", 0, &restarts(1)));
        assert!(tracker.record("a.service", 1_000, &restarts(2)));
        assert_eq!(tracker.len(), 2);
    }

    #[test]
    fn a_state_with_nothing_readable_is_not_tracked() {
        let mut tracker = Tracker::new(2);
        assert!(tracker.record("a.service", 0, &ServiceState::default()));
        assert_eq!(tracker.len(), 0);
    }

    #[test]
    fn units_that_left_the_list_are_forgotten() {
        let mut tracker = Tracker::new(10);
        tracker.record("a.service", 0, &restarts(1));
        tracker.record("b.service", 0, &restarts(1));
        tracker.forget_unlisted(&[entry("a.service", "active", "running")]);
        assert_eq!(tracker.len(), 1);
        assert_eq!(tracker.restarts("b.service"), None);
    }

    #[test]
    fn failed_and_restarting_units_are_read_first_and_other_services_in_rotation() {
        let mut tracker = Tracker::new(100);
        let entries = vec![
            entry("a.service", "active", "running"),
            entry("b.service", "failed", "failed"),
            entry("c.service", "active", "running"),
            entry("d.service", "activating", "auto-restart"),
            entry("e.service", "active", "running"),
            entry("f.socket", "active", "listening"),
            entry("g.service", "active", "running"),
        ];
        let first = tracker.choose(&entries, 4);
        let names: Vec<&str> =
            first.indices.iter().map(|index| entries[*index].name.as_str()).collect();
        assert_eq!(names, ["b.service", "d.service", "a.service", "c.service"]);
        let second = tracker.choose(&entries, 4);
        let names: Vec<&str> =
            second.indices.iter().map(|index| entries[*index].name.as_str()).collect();
        assert_eq!(names, ["b.service", "d.service", "e.service", "g.service"]);
        let third = tracker.choose(&entries, 4);
        let names: Vec<&str> =
            third.indices.iter().map(|index| entries[*index].name.as_str()).collect();
        assert_eq!(names, ["b.service", "d.service", "a.service", "c.service"]);
    }

    #[test]
    fn every_service_is_visited_within_a_bounded_number_of_rounds() {
        let mut tracker = Tracker::new(100);
        let entries: Vec<UnitEntry> = (0..50)
            .map(|index| entry(&format!("u{index:02}.service"), "active", "running"))
            .collect();
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..5 {
            for index in tracker.choose(&entries, 10).indices {
                seen.insert(index);
            }
        }
        assert_eq!(seen.len(), 50);
    }

    #[test]
    fn priority_units_beyond_the_budget_are_counted() {
        let mut tracker = Tracker::new(100);
        let entries: Vec<UnitEntry> =
            (0..6).map(|index| entry(&format!("u{index}.service"), "failed", "failed")).collect();
        let choice = tracker.choose(&entries, 4);
        assert_eq!(choice.indices.len(), 4);
        assert_eq!(choice.priority_left_out, 2);
    }

    #[test]
    fn units_that_do_not_fit_the_tracked_set_are_counted_and_not_read() {
        let mut tracker = Tracker::new(2);
        tracker.record("u0.service", 0, &restarts(1));
        let entries: Vec<UnitEntry> =
            (0..5).map(|index| entry(&format!("u{index}.service"), "active", "running")).collect();
        let choice = tracker.choose(&entries, 10);
        let names: Vec<&str> =
            choice.indices.iter().map(|index| entries[*index].name.as_str()).collect();
        assert_eq!(names, ["u0.service", "u1.service"]);
        assert_eq!(choice.untracked, 3);
    }

    #[test]
    fn units_that_are_not_loaded_services_are_never_read() {
        let mut tracker = Tracker::new(100);
        let mut missing = entry("gone.service", "inactive", "dead");
        missing.load_state = "not-found".to_owned();
        let entries = vec![
            missing,
            entry("x.timer", "active", "waiting"),
            entry("y.mount", "failed", "failed"),
        ];
        assert_eq!(tracker.choose(&entries, 10).indices, Vec::<usize>::new());
    }
}
