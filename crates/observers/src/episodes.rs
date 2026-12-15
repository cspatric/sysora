use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use sysora_telemetry::SeriesKey;

use crate::{Phase, Severity};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hysteresis {
    pub raise_after: u32,
    pub clear_after: u32,
}

impl Hysteresis {
    pub const fn new(raise_after: u32, clear_after: u32) -> Self {
        Self {
            raise_after: if raise_after == 0 { 1 } else { raise_after },
            clear_after: if clear_after == 0 { 1 } else { clear_after },
        }
    }
}

impl Default for Hysteresis {
    fn default() -> Self {
        Self::new(3, 3)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transition {
    pub phase: Phase,
    pub severity: Severity,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Vanished {
    pub key: SeriesKey,
    pub severity: Severity,
}

#[derive(Clone, Debug, Default)]
struct Entry {
    reported: Option<Severity>,
    streak: u32,
    lowering: u32,
    quiet: u32,
    touched: u64,
}

#[derive(Clone, Debug)]
pub struct Episodes {
    hysteresis: Hysteresis,
    entries: HashMap<SeriesKey, Entry>,
    round: u64,
}

impl Episodes {
    pub fn new(hysteresis: Hysteresis) -> Self {
        Self { hysteresis, entries: HashMap::new(), round: 0 }
    }

    pub fn begin_round(&mut self) {
        self.round += 1;
    }

    pub fn observe(&mut self, key: &SeriesKey, severity: Option<Severity>) -> Option<Transition> {
        let hysteresis = self.hysteresis;
        let entry = self.entries.entry(key.clone()).or_default();
        entry.touched = self.round;
        match (entry.reported, severity) {
            (None, None) => {
                entry.streak = 0;
                None
            }
            (None, Some(observed)) => {
                entry.streak += 1;
                if entry.streak < hysteresis.raise_after {
                    return None;
                }
                *entry =
                    Entry { reported: Some(observed), touched: entry.touched, ..Entry::default() };
                Some(Transition { phase: Phase::Raised, severity: observed })
            }
            (Some(reported), Some(observed)) => {
                entry.quiet = 0;
                if observed > reported {
                    entry.reported = Some(observed);
                    entry.lowering = 0;
                    return Some(Transition { phase: Phase::Updated, severity: observed });
                }
                if observed == reported {
                    entry.lowering = 0;
                    return None;
                }
                entry.lowering += 1;
                if entry.lowering < hysteresis.clear_after {
                    return None;
                }
                entry.reported = Some(observed);
                entry.lowering = 0;
                Some(Transition { phase: Phase::Updated, severity: observed })
            }
            (Some(reported), None) => {
                entry.lowering = 0;
                entry.quiet += 1;
                if entry.quiet < hysteresis.clear_after {
                    return None;
                }
                *entry = Entry { touched: entry.touched, ..Entry::default() };
                Some(Transition { phase: Phase::Cleared, severity: reported })
            }
        }
    }

    pub fn hold(&mut self, key: &SeriesKey) {
        if let Some(entry) = self.entries.get_mut(key) {
            entry.touched = self.round;
        }
    }

    pub fn finish_round(&mut self) -> Vec<Vanished> {
        let round = self.round;
        let mut vanished = Vec::new();
        self.entries.retain(|key, entry| {
            if entry.touched == round {
                return true;
            }
            if let Some(severity) = entry.reported {
                vanished.push(Vanished { key: key.clone(), severity });
            }
            false
        });
        vanished
    }

    pub fn active(&self) -> usize {
        self.entries.values().filter(|entry| entry.reported.is_some()).count()
    }

    pub fn is_active(&self, key: &SeriesKey) -> bool {
        self.entries.get(key).is_some_and(|entry| entry.reported.is_some())
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::SeriesKey;

    use super::{Episodes, Hysteresis};
    use crate::{Phase, Severity};

    fn key(name: &'static str) -> SeriesKey {
        SeriesKey::bare(name)
    }

    fn step(
        episodes: &mut Episodes,
        key: &SeriesKey,
        severity: Option<Severity>,
    ) -> Option<(Phase, Severity)> {
        episodes.begin_round();
        let transition = episodes.observe(key, severity).map(|t| (t.phase, t.severity));
        episodes.finish_round();
        transition
    }

    #[test]
    fn raises_only_after_enough_consecutive_observations() {
        let mut episodes = Episodes::new(Hysteresis::new(3, 2));
        let series = key("a");
        assert_eq!(step(&mut episodes, &series, Some(Severity::Warning)), None);
        assert_eq!(step(&mut episodes, &series, Some(Severity::Warning)), None);
        assert_eq!(
            step(&mut episodes, &series, Some(Severity::Warning)),
            Some((Phase::Raised, Severity::Warning))
        );
        assert_eq!(episodes.active(), 1);
    }

    #[test]
    fn a_series_is_active_only_while_it_has_a_reported_episode() {
        let mut episodes = Episodes::new(Hysteresis::new(1, 1));
        let series = key("a");
        assert!(!episodes.is_active(&series));
        step(&mut episodes, &series, Some(Severity::Warning));
        assert!(episodes.is_active(&series));
        step(&mut episodes, &series, None);
        assert!(!episodes.is_active(&series));
        assert!(!episodes.is_active(&key("never seen")));
    }

    #[test]
    fn a_quiet_round_resets_the_raise_streak() {
        let mut episodes = Episodes::new(Hysteresis::new(2, 2));
        let series = key("a");
        step(&mut episodes, &series, Some(Severity::Warning));
        step(&mut episodes, &series, None);
        assert_eq!(step(&mut episodes, &series, Some(Severity::Warning)), None);
        assert_eq!(
            step(&mut episodes, &series, Some(Severity::Warning)),
            Some((Phase::Raised, Severity::Warning))
        );
    }

    #[test]
    fn escalates_immediately_and_lowers_after_the_clear_streak() {
        let mut episodes = Episodes::new(Hysteresis::new(1, 2));
        let series = key("a");
        step(&mut episodes, &series, Some(Severity::Warning));
        assert_eq!(
            step(&mut episodes, &series, Some(Severity::Critical)),
            Some((Phase::Updated, Severity::Critical))
        );
        assert_eq!(step(&mut episodes, &series, Some(Severity::Warning)), None);
        assert_eq!(
            step(&mut episodes, &series, Some(Severity::Warning)),
            Some((Phase::Updated, Severity::Warning))
        );
    }

    #[test]
    fn clears_after_the_configured_quiet_rounds() {
        let mut episodes = Episodes::new(Hysteresis::new(1, 3));
        let series = key("a");
        step(&mut episodes, &series, Some(Severity::Critical));
        assert_eq!(step(&mut episodes, &series, None), None);
        assert_eq!(step(&mut episodes, &series, None), None);
        assert_eq!(step(&mut episodes, &series, None), Some((Phase::Cleared, Severity::Critical)));
        assert_eq!(episodes.active(), 0);
    }

    #[test]
    fn a_relapse_during_the_quiet_period_keeps_the_episode_open() {
        let mut episodes = Episodes::new(Hysteresis::new(1, 3));
        let series = key("a");
        step(&mut episodes, &series, Some(Severity::Warning));
        step(&mut episodes, &series, None);
        step(&mut episodes, &series, None);
        step(&mut episodes, &series, Some(Severity::Warning));
        assert_eq!(step(&mut episodes, &series, None), None);
        assert_eq!(episodes.active(), 1);
    }

    #[test]
    fn series_are_tracked_independently() {
        let mut episodes = Episodes::new(Hysteresis::new(1, 1));
        let first = key("a");
        let second = key("b");
        episodes.begin_round();
        assert!(episodes.observe(&first, Some(Severity::Warning)).is_some());
        assert!(episodes.observe(&second, None).is_none());
        episodes.finish_round();
        assert_eq!(episodes.active(), 1);
    }

    #[test]
    fn active_episodes_whose_series_vanished_are_reported_once() {
        let mut episodes = Episodes::new(Hysteresis::new(1, 3));
        let series = key("a");
        step(&mut episodes, &series, Some(Severity::Critical));
        episodes.begin_round();
        let vanished = episodes.finish_round();
        assert_eq!(vanished.len(), 1);
        assert_eq!(vanished[0].key, series);
        assert_eq!(vanished[0].severity, Severity::Critical);
        episodes.begin_round();
        assert_eq!(episodes.finish_round(), Vec::new());
        assert_eq!(episodes.active(), 0);
    }

    #[test]
    fn a_held_episode_stays_open_and_is_never_reported_as_vanished() {
        let mut episodes = Episodes::new(Hysteresis::new(1, 2));
        let series = key("a");
        step(&mut episodes, &series, Some(Severity::Critical));
        for _ in 0..6 {
            episodes.begin_round();
            episodes.hold(&series);
            assert_eq!(episodes.finish_round(), Vec::new());
        }
        assert_eq!(episodes.active(), 1);
        assert_eq!(step(&mut episodes, &series, None), None);
        assert_eq!(step(&mut episodes, &series, None), Some((Phase::Cleared, Severity::Critical)));
    }

    #[test]
    fn a_held_round_neither_advances_nor_resets_the_raise_streak() {
        let mut episodes = Episodes::new(Hysteresis::new(2, 2));
        let series = key("a");
        step(&mut episodes, &series, Some(Severity::Warning));
        episodes.begin_round();
        episodes.hold(&series);
        episodes.finish_round();
        assert_eq!(
            step(&mut episodes, &series, Some(Severity::Warning)),
            Some((Phase::Raised, Severity::Warning))
        );
    }

    #[test]
    fn holding_an_unknown_series_creates_nothing() {
        let mut episodes = Episodes::new(Hysteresis::new(1, 1));
        episodes.begin_round();
        episodes.hold(&key("never-seen"));
        episodes.finish_round();
        assert_eq!(episodes.active(), 0);
        episodes.begin_round();
        assert_eq!(episodes.finish_round(), Vec::new());
    }

    #[test]
    fn idle_entries_do_not_accumulate() {
        let mut episodes = Episodes::new(Hysteresis::default());
        for name in ["a", "b", "c"] {
            step(&mut episodes, &key(name), None);
        }
        episodes.begin_round();
        episodes.finish_round();
        assert_eq!(episodes.active(), 0);
    }

    #[test]
    fn zero_thresholds_are_raised_to_one() {
        let hysteresis = Hysteresis::new(0, 0);
        assert_eq!((hysteresis.raise_after, hysteresis.clear_after), (1, 1));
    }
}
