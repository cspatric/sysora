use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysora_collectors::CostClass;
use sysora_telemetry::{Timestamp, lossy_f64};

use crate::BudgetConfig;
use crate::budget::MIB;

const RELAPSE_WINDOWS: u32 = 10;
const MAX_PENALTY: u32 = 3;

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    #[default]
    Normal,
    Conserve,
    Minimal,
    Safe,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stretch {
    Keep,
    Multiply(u32),
    Pause,
}

impl Level {
    pub const ALL: [Self; 4] = [Self::Normal, Self::Conserve, Self::Minimal, Self::Safe];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Conserve => "conserve",
            Self::Minimal => "minimal",
            Self::Safe => "safe",
        }
    }

    pub const fn number(self) -> u8 {
        match self {
            Self::Normal => 0,
            Self::Conserve => 1,
            Self::Minimal => 2,
            Self::Safe => 3,
        }
    }

    pub const fn stretch(self, class: CostClass) -> Stretch {
        match (self, class) {
            (Self::Normal, _) | (_, CostClass::C0) | (Self::Conserve, CostClass::C1) => {
                Stretch::Keep
            }
            (Self::Conserve, CostClass::C2) | (Self::Minimal, CostClass::C1) => {
                Stretch::Multiply(2)
            }
            (Self::Conserve, CostClass::C3) => Stretch::Multiply(4),
            (Self::Minimal, CostClass::C2 | CostClass::C3) | (Self::Safe, _) => Stretch::Pause,
        }
    }

    pub const fn runs_models(self) -> bool {
        matches!(self, Self::Normal | Self::Conserve)
    }

    pub const fn keeps_tiers(self) -> bool {
        matches!(self, Self::Normal | Self::Conserve)
    }

    pub const fn allows_tools(self) -> bool {
        matches!(self, Self::Normal | Self::Conserve)
    }

    pub const fn allows_investigations(self) -> bool {
        matches!(self, Self::Normal)
    }

    const fn better(self) -> Option<Self> {
        match self {
            Self::Normal => None,
            Self::Conserve => Some(Self::Normal),
            Self::Minimal => Some(Self::Conserve),
            Self::Safe => Some(Self::Minimal),
        }
    }
}

impl fmt::Display for Level {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    pub cpu_seconds: Option<f64>,
    pub wall: Duration,
    pub rss_bytes: Option<u64>,
    pub round: Duration,
    pub queue_fill: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pressure {
    Cpu,
    Memory,
    Round,
    Queue,
}

impl Pressure {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Memory => "memory",
            Self::Round => "round",
            Self::Queue => "queue",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Limits {
    pub cpu_percent: f64,
    pub memory_bytes: u64,
    pub round_micros: u64,
    pub queue_fill: f64,
}

impl Limits {
    pub fn new(config: &BudgetConfig, interval: Duration, model_bytes: u64) -> Self {
        let round = Duration::try_from_secs_f64(interval.as_secs_f64() * config.round_share)
            .unwrap_or(interval);
        Self {
            cpu_percent: config.cpu_percent,
            memory_bytes: config.memory_bytes(model_bytes),
            round_micros: u64::try_from(round.as_micros()).unwrap_or(u64::MAX).max(1),
            queue_fill: config.queue_fill,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowSummary {
    pub rounds: u32,
    pub cpu_percent: Option<f64>,
    pub rss_bytes: Option<u64>,
    pub mean_round_micros: u64,
    pub queue_fill: f64,
    pub cpu_ratio: Option<f64>,
    pub memory_ratio: Option<f64>,
    pub round_ratio: f64,
    pub worst: Pressure,
    pub worst_ratio: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub at: Timestamp,
    pub from: Level,
    pub to: Level,
    pub reason: String,
    pub window: Option<WindowSummary>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitRequest {
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GovernorReport {
    pub enabled: bool,
    pub level: Level,
    pub since: Option<Timestamp>,
    pub reason: Option<String>,
    pub transitions: u64,
    pub windows: u64,
    pub rounds_per_window: u32,
    pub warm_windows: u32,
    pub over_windows: u32,
    pub calm_windows: u32,
    pub recover_windows_needed: u32,
    pub last_window: Option<WindowSummary>,
    pub limits: Limits,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Verdict {
    Calm,
    Steady,
    Warm,
    Over,
    Hard,
}

#[derive(Clone, Copy, Debug, Default)]
struct Accumulator {
    rounds: u32,
    cpu_seconds: f64,
    cpu_wall: f64,
    cpu_known: bool,
    rss_max: Option<u64>,
    round_total: Duration,
    queue_max: f64,
}

impl Accumulator {
    fn add(&mut self, reading: &Reading) {
        self.rounds += 1;
        if let Some(cpu) = reading.cpu_seconds {
            self.cpu_seconds += cpu;
            self.cpu_wall += reading.wall.as_secs_f64();
            self.cpu_known = true;
        }
        if let Some(rss) = reading.rss_bytes {
            self.rss_max = Some(self.rss_max.map_or(rss, |seen| seen.max(rss)));
        }
        self.round_total += reading.round;
        self.queue_max = self.queue_max.max(reading.queue_fill);
    }

    fn summary(&self, limits: &Limits, degrade_above: f64) -> WindowSummary {
        let cpu_percent = (self.cpu_known && self.cpu_wall > 0.0)
            .then_some(100.0 * self.cpu_seconds / self.cpu_wall);
        let cpu_ratio = cpu_percent.map(|percent| percent / limits.cpu_percent);
        let memory_ratio =
            self.rss_max.map(|rss| lossy_f64(rss) / lossy_f64(limits.memory_bytes.max(1)));
        let mean_round = self.round_total / self.rounds.max(1);
        let mean_round_micros = u64::try_from(mean_round.as_micros()).unwrap_or(u64::MAX);
        let round_ratio = lossy_f64(mean_round_micros) / lossy_f64(limits.round_micros.max(1));
        let mut worst = (Pressure::Round, round_ratio);
        for (resource, ratio) in [(Pressure::Cpu, cpu_ratio), (Pressure::Memory, memory_ratio)] {
            if let Some(ratio) = ratio.filter(|ratio| *ratio > worst.1) {
                worst = (resource, ratio);
            }
        }
        if worst.1 <= degrade_above && self.queue_max > limits.queue_fill {
            worst = (Pressure::Queue, self.queue_max / limits.queue_fill);
        }
        WindowSummary {
            rounds: self.rounds,
            cpu_percent,
            rss_bytes: self.rss_max,
            mean_round_micros,
            queue_fill: self.queue_max,
            cpu_ratio,
            memory_ratio,
            round_ratio,
            worst: worst.0,
            worst_ratio: worst.1,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Governor {
    config: BudgetConfig,
    limits: Limits,
    rounds_per_window: u32,
    level: Level,
    since: Option<Timestamp>,
    reason: Option<String>,
    accumulator: Accumulator,
    last_window: Option<WindowSummary>,
    windows: u64,
    transitions: u64,
    warm_run: u32,
    over_run: u32,
    calm_run: u32,
    exit_run: u32,
    penalty: u32,
    windows_since_recovery: Option<u32>,
    exit: Option<ExitRequest>,
}

impl Governor {
    pub fn new(config: &BudgetConfig, interval: Duration, model_bytes: u64) -> Self {
        Self {
            config: config.clone(),
            limits: Limits::new(config, interval, model_bytes),
            rounds_per_window: config.rounds_per_window(interval),
            level: Level::Normal,
            since: None,
            reason: None,
            accumulator: Accumulator::default(),
            last_window: None,
            windows: 0,
            transitions: 0,
            warm_run: 0,
            over_run: 0,
            calm_run: 0,
            exit_run: 0,
            penalty: 0,
            windows_since_recovery: None,
            exit: None,
        }
    }

    pub fn level(&self) -> Level {
        self.level
    }

    pub fn is_enabled(&self) -> bool {
        self.config.governor
    }

    pub fn exit_request(&self) -> Option<&ExitRequest> {
        self.exit.as_ref()
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    pub fn transitions(&self) -> u64 {
        self.transitions
    }

    pub fn last_window(&self) -> Option<WindowSummary> {
        self.last_window
    }

    pub fn reconfigure(
        &mut self,
        config: &BudgetConfig,
        interval: Duration,
        model_bytes: u64,
        at: Timestamp,
    ) -> Option<Change> {
        self.config = config.clone();
        self.limits = Limits::new(config, interval, model_bytes);
        self.rounds_per_window = config.rounds_per_window(interval);
        self.accumulator = Accumulator::default();
        self.warm_run = 0;
        self.over_run = 0;
        self.calm_run = 0;
        self.exit_run = 0;
        if config.governor || self.level == Level::Normal {
            return None;
        }
        let reason = "the governor was turned off by the configuration".to_owned();
        Some(self.move_to(Level::Normal, at, reason, None))
    }

    pub fn recover_windows_needed(&self) -> u32 {
        self.config.windows_to_recover.saturating_mul(1 << self.penalty)
    }

    pub fn report(&self) -> GovernorReport {
        GovernorReport {
            enabled: self.config.governor,
            level: self.level,
            since: self.since,
            reason: self.reason.clone(),
            transitions: self.transitions,
            windows: self.windows,
            rounds_per_window: self.rounds_per_window,
            warm_windows: self.warm_run,
            over_windows: self.over_run,
            calm_windows: self.calm_run,
            recover_windows_needed: self.recover_windows_needed(),
            last_window: self.last_window,
            limits: self.limits,
        }
    }

    pub fn observe(&mut self, reading: &Reading, at: Timestamp) -> Option<Change> {
        if !self.config.governor {
            return None;
        }
        self.accumulator.add(reading);
        if self.accumulator.rounds < self.rounds_per_window {
            return None;
        }
        let window = self.accumulator.summary(&self.limits, self.config.degrade_above);
        self.accumulator = Accumulator::default();
        self.windows += 1;
        self.last_window = Some(window);
        self.windows_since_recovery =
            self.windows_since_recovery.map(|windows| windows.saturating_add(1));
        let verdict = self.verdict(&window);
        self.settle(verdict, &window, at)
    }

    fn verdict(&self, window: &WindowSummary) -> Verdict {
        let config = &self.config;
        let ratios = [window.cpu_ratio, window.memory_ratio, Some(window.round_ratio)];
        let highest = ratios.iter().flatten().fold(0.0_f64, |top, ratio| top.max(*ratio));
        let queue_over = window.queue_fill > self.limits.queue_fill;
        let queue_calm = window.queue_fill < self.limits.queue_fill / 2.0;
        if highest >= config.hard_cap {
            Verdict::Hard
        } else if highest > 1.0 {
            Verdict::Over
        } else if highest > config.degrade_above || queue_over {
            Verdict::Warm
        } else if highest < config.recover_below && queue_calm {
            Verdict::Calm
        } else {
            Verdict::Steady
        }
    }

    fn settle(
        &mut self,
        verdict: Verdict,
        window: &WindowSummary,
        at: Timestamp,
    ) -> Option<Change> {
        self.warm_run = if verdict >= Verdict::Warm { self.warm_run + 1 } else { 0 };
        self.over_run = if verdict >= Verdict::Over { self.over_run + 1 } else { 0 };
        self.calm_run = if verdict == Verdict::Calm { self.calm_run + 1 } else { 0 };
        let memory_hard = window.memory_ratio.is_some_and(|ratio| ratio >= self.config.hard_cap);
        self.exit_run =
            if self.level == Level::Safe && memory_hard { self.exit_run + 1 } else { 0 };
        if self.exit_run >= self.config.windows_to_exit && self.exit.is_none() {
            self.exit = Some(ExitRequest { reason: self.exit_reason(window) });
        }
        if verdict == Verdict::Hard && self.level < Level::Safe {
            let reason = self.hard_reason(window);
            return Some(self.degrade(Level::Safe, at, reason, window));
        }
        let patience = self.config.windows_to_degrade;
        if self.level == Level::Normal && self.warm_run >= patience {
            let reason = self.sustained_reason(window, self.config.degrade_above, self.warm_run);
            return Some(self.degrade(Level::Conserve, at, reason, window));
        }
        if self.level == Level::Conserve && self.over_run >= patience {
            let reason = self.sustained_reason(window, 1.0, self.over_run);
            return Some(self.degrade(Level::Minimal, at, reason, window));
        }
        if let Some(better) = self.level.better()
            && self.calm_run >= self.recover_windows_needed()
        {
            let reason = self.calm_reason(self.calm_run);
            self.windows_since_recovery = Some(0);
            return Some(self.move_to(better, at, reason, Some(*window)));
        }
        None
    }

    fn degrade(
        &mut self,
        to: Level,
        at: Timestamp,
        reason: String,
        window: &WindowSummary,
    ) -> Change {
        match self.windows_since_recovery {
            Some(windows) if windows < RELAPSE_WINDOWS => {
                self.penalty = (self.penalty + 1).min(MAX_PENALTY);
            }
            Some(windows) if windows >= 2 * RELAPSE_WINDOWS => self.penalty = 0,
            _ => {}
        }
        self.windows_since_recovery = None;
        self.move_to(to, at, reason, Some(*window))
    }

    fn move_to(
        &mut self,
        to: Level,
        at: Timestamp,
        reason: String,
        window: Option<WindowSummary>,
    ) -> Change {
        let from = self.level;
        self.level = to;
        self.since = Some(at);
        self.reason = Some(reason.clone());
        self.transitions += 1;
        self.warm_run = 0;
        self.over_run = 0;
        self.calm_run = 0;
        self.exit_run = 0;
        Change { at, from, to, reason, window }
    }

    fn sustained_reason(&self, window: &WindowSummary, threshold: f64, windows: u32) -> String {
        if window.worst == Pressure::Queue {
            return format!(
                "a queue stayed above {:.0}% full for {windows} windows of {} rounds: {}",
                self.limits.queue_fill * 100.0,
                self.rounds_per_window,
                self.detail(window)
            );
        }
        format!(
            "{} stayed above {:.0}% of its budget for {windows} windows of {} rounds: {}",
            window.worst.as_str(),
            threshold * 100.0,
            self.rounds_per_window,
            self.detail(window)
        )
    }

    fn hard_reason(&self, window: &WindowSummary) -> String {
        format!("{} reached its hard cap: {}", window.worst.as_str(), self.detail(window))
    }

    fn exit_reason(&self, window: &WindowSummary) -> String {
        format!(
            "memory stayed above the hard cap for {} windows in the safe level, so the agent stops to be restarted: {}",
            self.config.windows_to_exit,
            self.detail(window)
        )
    }

    fn calm_reason(&self, windows: u32) -> String {
        format!(
            "every budget stayed below {:.0}% for {windows} windows",
            self.config.recover_below * 100.0
        )
    }

    fn detail(&self, window: &WindowSummary) -> String {
        let mut parts = Vec::new();
        if let Some(percent) = window.cpu_percent {
            parts.push(format!(
                "cpu {percent:.2}% of one core against {:.2}%",
                self.limits.cpu_percent
            ));
        }
        if let Some(rss) = window.rss_bytes {
            parts.push(format!(
                "memory {:.1} MiB against {:.1} MiB",
                lossy_f64(rss) / lossy_f64(MIB),
                lossy_f64(self.limits.memory_bytes) / lossy_f64(MIB)
            ));
        }
        parts.push(format!(
            "rounds {:.1} ms against {:.1} ms",
            lossy_f64(window.mean_round_micros) / 1_000.0,
            lossy_f64(self.limits.round_micros) / 1_000.0
        ));
        parts.push(format!("queues {:.0}% full", window.queue_fill * 100.0));
        parts.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sysora_collectors::CostClass;
    use sysora_telemetry::Timestamp;

    use super::{Change, Governor, Level, Reading, Stretch};
    use crate::BudgetConfig;
    use crate::budget::MIB;

    const INTERVAL: Duration = Duration::from_secs(10);

    fn config() -> BudgetConfig {
        BudgetConfig { window: Duration::from_secs(30), ..BudgetConfig::default() }
    }

    fn at(round: u64) -> Timestamp {
        Timestamp::from_unix_millis(1_700_000_000_000 + round * 10_000)
    }

    fn reading(cpu_percent: f64, rss_mib: u64) -> Reading {
        Reading {
            cpu_seconds: Some(cpu_percent / 100.0 * INTERVAL.as_secs_f64()),
            wall: INTERVAL,
            rss_bytes: Some(rss_mib * MIB),
            round: Duration::from_millis(5),
            queue_fill: 0.0,
        }
    }

    struct Run {
        governor: Governor,
        round: u64,
        changes: Vec<Change>,
    }

    impl Run {
        fn new(config: &BudgetConfig) -> Self {
            Self { governor: Governor::new(config, INTERVAL, 0), round: 0, changes: Vec::new() }
        }

        fn feed(&mut self, reading: &Reading, rounds: u64) {
            for _ in 0..rounds {
                self.round += 1;
                if let Some(change) = self.governor.observe(reading, at(self.round)) {
                    self.changes.push(change);
                }
            }
        }

        fn windows(&mut self, reading: &Reading, windows: u64) {
            let rounds = u64::from(self.governor.report().rounds_per_window);
            self.feed(reading, windows * rounds);
        }

        fn levels(&self) -> Vec<Level> {
            self.changes.iter().map(|change| change.to).collect()
        }
    }

    #[test]
    fn a_host_that_stays_within_its_budget_stays_in_the_normal_level() {
        let mut run = Run::new(&config());
        run.windows(&reading(0.04, 6), 50);
        assert_eq!(run.governor.level(), Level::Normal);
        assert_eq!(run.changes, []);
        assert_eq!(run.governor.report().windows, 50);
    }

    #[test]
    fn three_windows_above_eighty_percent_of_a_budget_move_the_agent_to_conserve() {
        let mut run = Run::new(&config());
        run.windows(&reading(0.9, 6), 2);
        assert_eq!(run.governor.level(), Level::Normal);
        run.windows(&reading(0.9, 6), 1);
        assert_eq!(run.levels(), [Level::Conserve]);
        let change = &run.changes[0];
        assert_eq!((change.from, change.to), (Level::Normal, Level::Conserve));
        assert!(
            change.reason.contains("cpu stayed above 80% of its budget for 3 windows"),
            "{}",
            change.reason
        );
        assert!(change.reason.contains("0.90% of one core against 1.00%"), "{}", change.reason);
    }

    #[test]
    fn a_window_that_dips_below_eighty_percent_restarts_the_count() {
        let mut run = Run::new(&config());
        run.windows(&reading(0.9, 6), 2);
        run.windows(&reading(0.5, 6), 1);
        run.windows(&reading(0.9, 6), 2);
        assert_eq!(run.governor.level(), Level::Normal);
        run.windows(&reading(0.9, 6), 1);
        assert_eq!(run.governor.level(), Level::Conserve);
    }

    #[test]
    fn memory_over_eighty_percent_of_its_budget_counts_like_cpu() {
        let mut run = Run::new(&config());
        run.windows(&reading(0.01, 85), 3);
        assert_eq!(run.levels(), [Level::Conserve]);
        assert!(
            run.changes[0].reason.starts_with("memory stayed above 80%"),
            "{}",
            run.changes[0].reason
        );
    }

    #[test]
    fn a_queue_above_half_full_counts_as_pressure() {
        let mut run = Run::new(&config());
        let full = Reading { queue_fill: 0.7, ..reading(0.01, 6) };
        run.windows(&full, 3);
        assert_eq!(run.levels(), [Level::Conserve]);
        assert!(run.changes[0].reason.contains("queues 70% full"), "{}", run.changes[0].reason);
    }

    #[test]
    fn slow_rounds_count_as_pressure() {
        let mut run = Run::new(&config());
        let slow = Reading { round: Duration::from_millis(4_500), ..reading(0.01, 6) };
        run.windows(&slow, 3);
        assert_eq!(run.levels(), [Level::Conserve]);
        assert!(
            run.changes[0].reason.starts_with("round stayed above"),
            "{}",
            run.changes[0].reason
        );
    }

    #[test]
    fn three_more_windows_above_the_budget_move_the_agent_to_minimal() {
        let mut run = Run::new(&config());
        run.windows(&reading(1.2, 6), 3);
        assert_eq!(run.levels(), [Level::Conserve]);
        run.windows(&reading(1.2, 6), 2);
        assert_eq!(run.governor.level(), Level::Conserve);
        run.windows(&reading(1.2, 6), 1);
        assert_eq!(run.levels(), [Level::Conserve, Level::Minimal]);
        assert!(
            run.changes[1].reason.contains("above 100% of its budget"),
            "{}",
            run.changes[1].reason
        );
    }

    #[test]
    fn a_hard_cap_moves_the_agent_to_safe_at_once_from_any_level() {
        let mut run = Run::new(&config());
        run.windows(&reading(0.01, 160), 1);
        assert_eq!(run.levels(), [Level::Safe]);
        assert!(
            run.changes[0].reason.contains("memory reached its hard cap"),
            "{}",
            run.changes[0].reason
        );
    }

    #[test]
    fn levels_return_one_step_at_a_time_after_three_calm_windows_each() {
        let mut run = Run::new(&config());
        run.windows(&reading(0.01, 160), 1);
        assert_eq!(run.governor.level(), Level::Safe);
        run.windows(&reading(0.1, 6), 2);
        assert_eq!(run.governor.level(), Level::Safe);
        run.windows(&reading(0.1, 6), 1);
        assert_eq!(run.governor.level(), Level::Minimal);
        run.windows(&reading(0.1, 6), 3);
        assert_eq!(run.governor.level(), Level::Conserve);
        run.windows(&reading(0.1, 6), 3);
        assert_eq!(run.governor.level(), Level::Normal);
        assert_eq!(run.levels(), [Level::Safe, Level::Minimal, Level::Conserve, Level::Normal]);
    }

    #[test]
    fn a_load_between_sixty_and_eighty_percent_neither_degrades_nor_recovers() {
        let mut run = Run::new(&config());
        run.windows(&reading(0.9, 6), 3);
        assert_eq!(run.governor.level(), Level::Conserve);
        run.windows(&reading(0.7, 6), 20);
        assert_eq!(run.governor.level(), Level::Conserve);
        assert_eq!(run.changes.len(), 1);
    }

    #[test]
    fn a_load_that_hovers_around_the_threshold_does_not_flap() {
        let mut run = Run::new(&config());
        let high = reading(0.85, 6);
        let low = reading(0.75, 6);
        for _ in 0..40 {
            run.windows(&high, 1);
            run.windows(&low, 1);
        }
        assert!(run.changes.len() <= 1, "{:?}", run.levels());
    }

    #[test]
    fn relapsing_soon_after_a_recovery_makes_the_next_recovery_wait_longer() {
        let mut run = Run::new(&config());
        let busy = reading(0.9, 6);
        let idle = reading(0.1, 6);
        run.windows(&busy, 3);
        assert_eq!(run.governor.recover_windows_needed(), 3);
        run.windows(&idle, 3);
        assert_eq!(run.governor.level(), Level::Normal);
        run.windows(&busy, 3);
        assert_eq!(run.governor.level(), Level::Conserve);
        assert_eq!(run.governor.recover_windows_needed(), 6);
        run.windows(&idle, 5);
        assert_eq!(run.governor.level(), Level::Conserve);
        run.windows(&idle, 1);
        assert_eq!(run.governor.level(), Level::Normal);
    }

    #[test]
    fn the_wait_is_capped_and_a_long_calm_resets_it() {
        let mut run = Run::new(&config());
        let busy = reading(0.9, 6);
        let idle = reading(0.1, 6);
        for _ in 0..6 {
            run.windows(&busy, 3);
            run.windows(&idle, run.governor.recover_windows_needed().into());
        }
        assert_eq!(run.governor.recover_windows_needed(), 24);
        run.windows(&idle, 30);
        run.windows(&busy, 3);
        assert_eq!(run.governor.level(), Level::Conserve);
        assert_eq!(run.governor.recover_windows_needed(), 3);
    }

    #[test]
    fn memory_over_the_hard_cap_in_the_safe_level_asks_the_agent_to_exit_with_the_reason() {
        let mut run = Run::new(&config());
        run.windows(&reading(0.01, 160), 1);
        assert!(run.governor.exit_request().is_none());
        run.windows(&reading(0.01, 160), 2);
        assert!(run.governor.exit_request().is_none());
        run.windows(&reading(0.01, 160), 1);
        let exit = run.governor.exit_request().unwrap();
        assert!(exit.reason.contains("the agent stops to be restarted"), "{}", exit.reason);
        assert!(exit.reason.contains("memory"), "{}", exit.reason);
    }

    #[test]
    fn a_memory_drop_in_the_safe_level_cancels_the_exit() {
        let mut run = Run::new(&config());
        run.windows(&reading(0.01, 160), 3);
        run.windows(&reading(0.01, 90), 1);
        run.windows(&reading(0.01, 160), 2);
        assert!(run.governor.exit_request().is_none());
    }

    #[test]
    fn unknown_measurements_are_not_counted_as_zero() {
        let mut run = Run::new(&config());
        let unknown = Reading { cpu_seconds: None, rss_bytes: None, ..reading(0.0, 0) };
        run.windows(&unknown, 2);
        let window = run.governor.report().last_window.unwrap();
        assert_eq!((window.cpu_percent, window.rss_bytes), (None, None));
        assert_eq!((window.cpu_ratio, window.memory_ratio), (None, None));
    }

    #[test]
    fn the_cpu_share_is_cpu_time_over_wall_time_of_the_window() {
        let mut run = Run::new(&config());
        run.windows(&reading(0.5, 6), 1);
        let window = run.governor.report().last_window.unwrap();
        assert!((window.cpu_percent.unwrap() - 0.5).abs() < 1e-9);
        assert!((window.cpu_ratio.unwrap() - 0.5).abs() < 1e-9);
        assert_eq!(window.rss_bytes, Some(6 * MIB));
    }

    #[test]
    fn the_models_that_are_loaded_raise_the_memory_budget() {
        let mut governor = Governor::new(&config(), INTERVAL, 50 * MIB);
        assert_eq!(governor.limits().memory_bytes, 150 * MIB);
        let mut changes = Vec::new();
        for round in 1..=18 {
            changes.extend(governor.observe(&reading(0.01, 120), at(round)));
        }
        assert_eq!(changes, []);
    }

    #[test]
    fn a_disabled_governor_never_moves_and_never_measures() {
        let off = BudgetConfig { governor: false, ..config() };
        let mut run = Run::new(&off);
        run.windows(&reading(50.0, 900), 10);
        assert_eq!(run.governor.level(), Level::Normal);
        assert_eq!(run.governor.report().windows, 0);
        assert!(!run.governor.is_enabled());
    }

    #[test]
    fn turning_the_governor_off_returns_the_agent_to_normal_and_says_why() {
        let mut run = Run::new(&config());
        run.windows(&reading(1.2, 6), 3);
        assert_eq!(run.governor.level(), Level::Conserve);
        let off = BudgetConfig { governor: false, ..config() };
        let change = run.governor.reconfigure(&off, INTERVAL, 0, at(1_000)).unwrap();
        assert_eq!((change.from, change.to), (Level::Conserve, Level::Normal));
        assert!(change.reason.contains("turned off"));
        assert_eq!(run.governor.level(), Level::Normal);
    }

    #[test]
    fn new_budgets_apply_to_the_next_window_and_keep_the_level() {
        let mut run = Run::new(&config());
        run.windows(&reading(0.9, 6), 3);
        assert_eq!(run.governor.level(), Level::Conserve);
        let wider = BudgetConfig { cpu_percent: 4.0, ..config() };
        assert!(run.governor.reconfigure(&wider, INTERVAL, 0, at(500)).is_none());
        assert_eq!(run.governor.level(), Level::Conserve);
        assert_eq!(run.governor.limits().cpu_percent, 4.0);
        run.windows(&reading(0.9, 6), 3);
        assert_eq!(run.governor.level(), Level::Normal);
    }

    #[test]
    fn the_stretch_of_each_class_follows_the_levels_of_the_budgets_page() {
        use Stretch::{Keep, Multiply, Pause};
        let table = [
            (Level::Normal, [Keep, Keep, Keep, Keep]),
            (Level::Conserve, [Keep, Keep, Multiply(2), Multiply(4)]),
            (Level::Minimal, [Keep, Multiply(2), Pause, Pause]),
            (Level::Safe, [Keep, Pause, Pause, Pause]),
        ];
        for (level, expected) in table {
            let actual = CostClass::ALL.map(|class| level.stretch(class));
            assert_eq!(actual, expected, "{level}");
        }
    }

    #[test]
    fn what_each_level_allows_matches_the_budgets_page() {
        let allowed = |level: Level| {
            (
                level.runs_models(),
                level.keeps_tiers(),
                level.allows_tools(),
                level.allows_investigations(),
            )
        };
        assert_eq!(allowed(Level::Normal), (true, true, true, true));
        assert_eq!(allowed(Level::Conserve), (true, true, true, false));
        assert_eq!(allowed(Level::Minimal), (false, false, false, false));
        assert_eq!(allowed(Level::Safe), (false, false, false, false));
    }

    #[test]
    fn levels_are_ordered_numbered_and_named() {
        let levels = Level::ALL;
        assert!(levels.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(levels.map(Level::number), [0, 1, 2, 3]);
        assert_eq!(
            levels.map(|level| level.to_string()),
            ["normal", "conserve", "minimal", "safe"]
        );
        assert_eq!(serde_json::to_string(&Level::Conserve).unwrap(), "\"conserve\"");
    }

    #[test]
    fn a_window_has_at_least_three_rounds_even_when_the_interval_is_long() {
        let config = BudgetConfig { window: Duration::from_secs(10), ..BudgetConfig::default() };
        let mut governor = Governor::new(&config, Duration::from_secs(60), 0);
        assert_eq!(governor.report().rounds_per_window, 3);
        for round in 1..=2 {
            governor.observe(&reading(0.01, 6), at(round));
        }
        assert_eq!(governor.report().windows, 0);
        governor.observe(&reading(0.01, 6), at(3));
        assert_eq!(governor.report().windows, 1);
    }

    #[test]
    fn the_report_names_the_state_of_the_machine() {
        let mut run = Run::new(&config());
        run.windows(&reading(0.9, 6), 2);
        let report = run.governor.report();
        assert_eq!((report.level, report.warm_windows, report.windows), (Level::Normal, 2, 2));
        assert_eq!(report.transitions, 0);
        run.windows(&reading(0.9, 6), 1);
        let report = run.governor.report();
        assert_eq!((report.level, report.transitions), (Level::Conserve, 1));
        assert!(report.since.is_some() && report.reason.is_some());
    }
}
