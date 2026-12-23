use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const MAX_SOURCE_NAME: usize = 64;

pub const OVERFLOW_SOURCE: &str = "other";

const MAX_CATCH_UP: u32 = 32;

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SamplingSettings {
    pub enabled: bool,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub window: Duration,
    pub budget_per_window: u32,
    pub max_sources: usize,
    pub max_one_in: u32,
}

impl Default for SamplingSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            window: Duration::from_secs(10),
            budget_per_window: 1000,
            max_sources: 64,
            max_one_in: 1024,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum SamplingProblem {
    #[error("sampling.window must be between 1s and 1h")]
    Window,
    #[error("sampling.budget_per_window must be at least 1")]
    Budget,
    #[error("sampling.max_sources must be between 1 and 1024")]
    Sources,
    #[error("sampling.max_one_in must be between 1 and 65536")]
    OneIn,
}

impl SamplingSettings {
    pub fn validate(&self) -> Result<(), SamplingProblem> {
        if self.window < Duration::from_secs(1) || self.window > Duration::from_secs(3600) {
            return Err(SamplingProblem::Window);
        }
        if self.budget_per_window == 0 {
            return Err(SamplingProblem::Budget);
        }
        if !(1..=1024).contains(&self.max_sources) {
            return Err(SamplingProblem::Sources);
        }
        if !(1..=65_536).contains(&self.max_one_in) {
            return Err(SamplingProblem::OneIn);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Accept,
    Drop,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceState {
    pub source: String,
    pub offered: u64,
    pub accepted: u64,
    pub dropped: u64,
    pub one_in: u32,
    pub window_offered: u64,
    pub window_accepted: u64,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SamplingSnapshot {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub budget_per_window: u32,
    #[serde(default)]
    pub sources: Vec<SourceState>,
    #[serde(default)]
    pub diverted_to_other: u64,
}

#[derive(Debug)]
struct Source {
    window_start: Instant,
    window_offered: u64,
    window_accepted: u64,
    one_in: u32,
    sequence: u64,
    offered: u64,
    accepted: u64,
    dropped: u64,
}

impl Source {
    fn new(now: Instant) -> Self {
        Self {
            window_start: now,
            window_offered: 0,
            window_accepted: 0,
            one_in: 1,
            sequence: 0,
            offered: 0,
            accepted: 0,
            dropped: 0,
        }
    }

    fn roll(&mut self, settings: &SamplingSettings, now: Instant) {
        let elapsed = now.saturating_duration_since(self.window_start);
        if elapsed < settings.window {
            return;
        }
        let budget = u64::from(settings.budget_per_window);
        if self.window_offered > budget {
            let wanted = self.window_offered.div_ceil(budget);
            self.one_in = u32::try_from(wanted).unwrap_or(u32::MAX).min(settings.max_one_in);
        } else if self.window_offered.saturating_mul(2) <= budget {
            self.one_in = (self.one_in / 2).max(1);
        }
        let window_nanos = settings.window.as_nanos().max(1);
        let empty = (elapsed.as_nanos() / window_nanos).saturating_sub(1);
        for _ in 0..empty.min(u128::from(MAX_CATCH_UP)) {
            self.one_in = (self.one_in / 2).max(1);
        }
        self.window_start = now;
        self.window_offered = 0;
        self.window_accepted = 0;
    }

    fn decide(&mut self, settings: &SamplingSettings) -> Decision {
        self.offered = self.offered.saturating_add(1);
        self.window_offered = self.window_offered.saturating_add(1);
        let turn = self.sequence % u64::from(self.one_in);
        self.sequence = self.sequence.wrapping_add(1);
        if turn == 0 && self.window_accepted < u64::from(settings.budget_per_window) {
            self.accepted = self.accepted.saturating_add(1);
            self.window_accepted += 1;
            Decision::Accept
        } else {
            self.dropped = self.dropped.saturating_add(1);
            Decision::Drop
        }
    }

    fn state(&self, name: &str) -> SourceState {
        SourceState {
            source: name.to_owned(),
            offered: self.offered,
            accepted: self.accepted,
            dropped: self.dropped,
            one_in: self.one_in,
            window_offered: self.window_offered,
            window_accepted: self.window_accepted,
        }
    }
}

#[derive(Debug)]
pub struct SamplingBoard {
    settings: SamplingSettings,
    sources: BTreeMap<String, Source>,
    other: Option<Source>,
    diverted: u64,
}

fn clipped(name: &str) -> &str {
    let mut end = name.len().min(MAX_SOURCE_NAME);
    while end > 0 && !name.is_char_boundary(end) {
        end -= 1;
    }
    &name[..end]
}

impl SamplingBoard {
    pub fn new(settings: SamplingSettings) -> Result<Self, SamplingProblem> {
        settings.validate()?;
        Ok(Self { settings, sources: BTreeMap::new(), other: None, diverted: 0 })
    }

    pub fn settings(&self) -> &SamplingSettings {
        &self.settings
    }

    pub fn offer(&mut self, source: &str, now: Instant) -> Decision {
        if !self.settings.enabled {
            return Decision::Accept;
        }
        let name = clipped(source);
        let settings = &self.settings;
        let target = if self.sources.contains_key(name) || self.sources.len() < settings.max_sources
        {
            self.sources.entry(name.to_owned()).or_insert_with(|| Source::new(now))
        } else {
            self.diverted = self.diverted.saturating_add(1);
            self.other.get_or_insert_with(|| Source::new(now))
        };
        target.roll(settings, now);
        target.decide(settings)
    }

    pub fn snapshot(&self) -> SamplingSnapshot {
        let mut sources: Vec<SourceState> =
            self.sources.iter().map(|(name, source)| source.state(name)).collect();
        if let Some(other) = &self.other {
            sources.push(other.state(OVERFLOW_SOURCE));
        }
        SamplingSnapshot {
            enabled: self.settings.enabled,
            budget_per_window: self.settings.budget_per_window,
            sources,
            diverted_to_other: self.diverted,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SharedSampling {
    board: Arc<Mutex<SamplingBoard>>,
}

impl SharedSampling {
    pub fn new(settings: SamplingSettings) -> Result<Self, SamplingProblem> {
        Ok(Self { board: Arc::new(Mutex::new(SamplingBoard::new(settings)?)) })
    }

    pub fn offer(&self, source: &str, now: Instant) -> Decision {
        self.board.lock().unwrap_or_else(PoisonError::into_inner).offer(source, now)
    }

    pub fn snapshot(&self) -> SamplingSnapshot {
        self.board.lock().unwrap_or_else(PoisonError::into_inner).snapshot()
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{Decision, SamplingBoard, SamplingProblem, SamplingSettings, SharedSampling};

    fn settings(budget: u32) -> SamplingSettings {
        SamplingSettings {
            enabled: true,
            window: Duration::from_secs(10),
            budget_per_window: budget,
            max_sources: 4,
            max_one_in: 64,
        }
    }

    fn feed(
        board: &mut SamplingBoard,
        source: &str,
        start: Instant,
        second: u64,
        count: u32,
    ) -> u32 {
        let mut accepted = 0;
        for index in 0..count {
            let at = start + Duration::from_millis(second * 1000 + u64::from(index % 1000));
            if board.offer(source, at) == Decision::Accept {
                accepted += 1;
            }
        }
        accepted
    }

    #[test]
    fn a_disabled_board_accepts_everything_and_keeps_no_state() {
        let mut board = SamplingBoard::new(SamplingSettings::default()).unwrap();
        let start = Instant::now();
        for _ in 0..10_000 {
            assert_eq!(board.offer("kmsg", start), Decision::Accept);
        }
        assert_eq!(board.snapshot().sources.len(), 0);
        assert!(!board.snapshot().enabled);
    }

    #[test]
    fn under_budget_nothing_is_dropped() {
        let mut board = SamplingBoard::new(settings(100)).unwrap();
        let start = Instant::now();
        for window in 0..5 {
            assert_eq!(feed(&mut board, "journal", start, window * 10, 80), 80);
        }
        let state = &board.snapshot().sources[0];
        assert_eq!(state.dropped, 0);
        assert_eq!(state.offered, 400);
        assert_eq!(state.one_in, 1);
    }

    #[test]
    fn the_budget_is_a_hard_cap_per_window() {
        let mut board = SamplingBoard::new(settings(100)).unwrap();
        let start = Instant::now();
        for window in 0..6 {
            let accepted = feed(&mut board, "journal", start, window * 10, 5000);
            assert!(accepted <= 100, "window {window}: {accepted}");
        }
        let state = &board.snapshot().sources[0];
        assert_eq!(state.offered, 30_000);
        assert_eq!(state.accepted + state.dropped, state.offered);
        assert!(state.dropped > 0);
    }

    #[test]
    fn the_rate_adapts_to_the_load_and_spreads_the_accepted_events() {
        let mut board = SamplingBoard::new(settings(100)).unwrap();
        let start = Instant::now();
        feed(&mut board, "journal", start, 0, 5000);
        feed(&mut board, "journal", start, 10, 5000);
        let state = board.snapshot().sources.remove(0);
        assert_eq!(state.one_in, 50);
        let accepted = feed(&mut board, "journal", start, 20, 5000);
        assert_eq!(accepted, 100);
    }

    #[test]
    fn the_rate_relaxes_gradually_when_the_load_drops() {
        let mut board = SamplingBoard::new(settings(100)).unwrap();
        let start = Instant::now();
        feed(&mut board, "journal", start, 0, 6400);
        feed(&mut board, "journal", start, 10, 10);
        let after_burst = board.snapshot().sources[0].one_in;
        assert_eq!(after_burst, 64);
        let mut previous = after_burst;
        for window in 2..10 {
            feed(&mut board, "journal", start, window * 10, 10);
            let current = board.snapshot().sources[0].one_in;
            assert!(current <= previous);
            previous = current;
        }
        assert_eq!(previous, 1);
    }

    #[test]
    fn idle_gaps_count_as_empty_windows() {
        let mut board = SamplingBoard::new(settings(100)).unwrap();
        let start = Instant::now();
        feed(&mut board, "journal", start, 0, 6400);
        feed(&mut board, "journal", start, 10, 10);
        assert_eq!(board.snapshot().sources[0].one_in, 64);
        feed(&mut board, "journal", start, 400, 1);
        assert_eq!(board.snapshot().sources[0].one_in, 1);
    }

    #[test]
    fn sources_are_independent() {
        let mut board = SamplingBoard::new(settings(10)).unwrap();
        let start = Instant::now();
        assert!(feed(&mut board, "noisy", start, 0, 1000) <= 10);
        assert_eq!(feed(&mut board, "quiet", start, 0, 5), 5);
        let snapshot = board.snapshot();
        assert_eq!(snapshot.sources.len(), 2);
        let quiet = snapshot.sources.iter().find(|state| state.source == "quiet").unwrap();
        assert_eq!(quiet.dropped, 0);
    }

    #[test]
    fn the_number_of_sources_is_bounded_and_the_overflow_is_counted() {
        let mut board = SamplingBoard::new(settings(10)).unwrap();
        let start = Instant::now();
        for index in 0..100 {
            board.offer(&format!("source-{index}"), start);
        }
        let snapshot = board.snapshot();
        assert_eq!(snapshot.sources.len(), 5);
        assert_eq!(snapshot.diverted_to_other, 96);
        let other = snapshot.sources.iter().find(|state| state.source == "other").unwrap();
        assert_eq!(other.offered, 96);
    }

    #[test]
    fn long_source_names_are_clipped_without_splitting_a_character() {
        let mut board = SamplingBoard::new(settings(10)).unwrap();
        let name = "é".repeat(100);
        board.offer(&name, Instant::now());
        let snapshot = board.snapshot();
        assert!(snapshot.sources[0].source.len() <= super::MAX_SOURCE_NAME);
        assert!(snapshot.sources[0].source.chars().all(|character| character == 'é'));
    }

    #[test]
    fn a_clock_that_goes_backwards_does_not_panic_or_reset_the_window() {
        let mut board = SamplingBoard::new(settings(10)).unwrap();
        let earlier = Instant::now();
        let start = earlier + Duration::from_secs(100);
        board.offer("a", start);
        board.offer("a", earlier + Duration::from_secs(50));
        assert_eq!(board.snapshot().sources[0].offered, 2);
    }

    #[test]
    fn the_same_inputs_give_the_same_decisions() {
        let start = Instant::now();
        let run = || {
            let mut board = SamplingBoard::new(settings(7)).unwrap();
            (0..3000)
                .map(|index| {
                    board.offer("x", start + Duration::from_millis(index * 7)) == Decision::Accept
                })
                .collect::<Vec<bool>>()
        };
        assert_eq!(run(), run());
    }

    #[test]
    fn settings_are_validated() {
        let bad = |change: fn(&mut SamplingSettings)| {
            let mut value = settings(10);
            change(&mut value);
            value.validate()
        };
        assert_eq!(
            bad(|value| value.window = Duration::from_millis(500)),
            Err(SamplingProblem::Window)
        );
        assert_eq!(
            bad(|value| value.window = Duration::from_secs(7200)),
            Err(SamplingProblem::Window)
        );
        assert_eq!(bad(|value| value.budget_per_window = 0), Err(SamplingProblem::Budget));
        assert_eq!(bad(|value| value.max_sources = 0), Err(SamplingProblem::Sources));
        assert_eq!(bad(|value| value.max_sources = 2000), Err(SamplingProblem::Sources));
        assert_eq!(bad(|value| value.max_one_in = 0), Err(SamplingProblem::OneIn));
        assert!(
            SamplingBoard::new(SamplingSettings { budget_per_window: 0, ..settings(1) }).is_err()
        );
    }

    #[test]
    fn settings_round_trip_through_toml_and_reject_unknown_keys() {
        let parsed: SamplingSettings =
            toml::from_str("enabled = true\nwindow = \"30s\"\nbudget_per_window = 5\n").unwrap();
        assert!(parsed.enabled);
        assert_eq!(parsed.window, Duration::from_secs(30));
        assert_eq!(parsed.budget_per_window, 5);
        assert!(toml::from_str::<SamplingSettings>("rate = 1").is_err());
        assert_eq!(toml::from_str::<SamplingSettings>("").unwrap(), SamplingSettings::default());
    }

    #[test]
    fn the_shared_board_can_be_used_from_several_threads() {
        let shared = SharedSampling::new(settings(1000)).unwrap();
        let start = Instant::now();
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let shared = shared.clone();
                std::thread::spawn(move || {
                    for _ in 0..500 {
                        shared.offer("kmsg", start);
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(shared.snapshot().sources[0].offered, 2000);
    }

    #[test]
    fn the_snapshot_serializes_and_old_files_without_it_still_load() {
        let mut board = SamplingBoard::new(settings(10)).unwrap();
        board.offer("kmsg", Instant::now());
        let json = serde_json::to_string(&board.snapshot()).unwrap();
        let back: super::SamplingSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(back, board.snapshot());
        let empty: super::SamplingSnapshot = serde_json::from_str("{}").unwrap();
        assert!(!empty.enabled);
        assert_eq!(empty.sources.len(), 0);
    }
}
