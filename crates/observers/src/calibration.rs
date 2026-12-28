use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysora_event_engine::{QuantileSketch, SketchInsert, SketchState};
use sysora_telemetry::Timestamp;
use thiserror::Error;

pub const CHUNKS: usize = 4;
pub const MAX_LEARNED_ENTRIES: usize = 256;
pub const LEARNED_SCHEMA: u32 = 1;
pub const SKETCH_RELATIVE_ERROR: f64 = 0.01;
pub const SKETCH_BUCKETS: usize = 512;
pub const MIN_CHUNK_OBSERVATIONS: u64 = 5;
pub const MIN_STEP_CAP: Duration = Duration::from_secs(60);
pub const STEP_CAP_ROUNDS: u32 = 6;
pub const MIN_WARMUP: Duration = Duration::from_secs(60);
pub const MAX_WARMUP: Duration = Duration::from_secs(30 * 24 * 3_600);
pub const MAX_MARGIN: f64 = 10.0;
pub const MIN_WARMUP_ROUNDS: u32 = 40;

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum CalibrationProblem {
    #[error("the warm-up must be between 1m and 30d")]
    Warmup,
    #[error(
        "the warm-up must cover at least {MIN_WARMUP_ROUNDS} rounds, so each quarter holds enough readings"
    )]
    WarmupShort,
    #[error("the host quantile must be above 0.5 and below 1")]
    Quantile,
    #[error("the margin must be between 1 and 10")]
    Margin,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HostCalibration {
    pub warmup: Duration,
    pub quantile: f64,
    pub margin: f64,
    pub interval: Duration,
}

impl HostCalibration {
    pub fn validate(&self) -> Result<(), CalibrationProblem> {
        if self.warmup < MIN_WARMUP || self.warmup > MAX_WARMUP {
            return Err(CalibrationProblem::Warmup);
        }
        if self.warmup < self.interval.saturating_mul(MIN_WARMUP_ROUNDS) {
            return Err(CalibrationProblem::WarmupShort);
        }
        if !(self.quantile > 0.5 && self.quantile < 1.0) {
            return Err(CalibrationProblem::Quantile);
        }
        if !(1.0..=MAX_MARGIN).contains(&self.margin) {
            return Err(CalibrationProblem::Margin);
        }
        Ok(())
    }

    fn warmup_millis(&self) -> u64 {
        u64::try_from(self.warmup.as_millis()).unwrap_or(u64::MAX).max(1)
    }

    fn step_cap_millis(&self) -> u64 {
        let cap = self.interval.saturating_mul(STEP_CAP_ROUNDS).max(MIN_STEP_CAP);
        u64::try_from(cap.as_millis()).unwrap_or(u64::MAX)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalibrationState {
    Warming,
    Learned,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CalibrationReport {
    pub model: String,
    pub output: String,
    pub state: CalibrationState,
    pub progress: f64,
    pub warmup_seconds: u64,
    pub elapsed_seconds: u64,
    pub observations: u64,
    pub host_quantile: f64,
    pub margin: f64,
    pub pack_warning: Option<f64>,
    pub pack_critical: Option<f64>,
    pub learned: Option<f64>,
    pub host_limit: Option<f64>,
    pub effective_warning: Option<f64>,
    pub effective_critical: Option<f64>,
    pub can_alert: bool,
    pub held_back: u64,
}

impl CalibrationReport {
    pub fn describe(&self) -> String {
        let name = if self.output.is_empty() {
            self.model.clone()
        } else {
            format!("{}/{}", self.model, self.output)
        };
        match self.state {
            CalibrationState::Warming => format!(
                "{name} warming {:.0}% ({} of {} s observed, {} readings), findings are held back",
                self.progress * 100.0,
                self.elapsed_seconds,
                self.warmup_seconds,
                self.observations
            ),
            CalibrationState::Learned => {
                let pack = self
                    .pack_warning
                    .map_or_else(|| "none".to_owned(), |limit| format!("{limit:.3}"));
                let learned = self.learned.map_or_else(
                    || "none".to_owned(),
                    |value| format!("{value:.3} (limit {:.3})", value * self.margin),
                );
                let tail = if self.can_alert { "" } else { ", cannot alert: the limit is above 1" };
                format!(
                    "{name} learned p{:.0} {learned}, pack warning {pack}, {} held back{tail}",
                    self.host_quantile * 100.0,
                    self.held_back
                )
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LearnedEntry {
    pub key: String,
    pub warmup_ms: u64,
    pub quantile: f64,
    pub progress_ms: u64,
    pub observations: u64,
    pub learned: Option<f64>,
    pub chunks: Vec<SketchState>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restore {
    Restored,
    SettingsChanged,
    Invalid,
}

#[derive(Debug)]
pub(crate) struct OutputBaseline {
    key: String,
    chunks: Vec<QuantileSketch>,
    progress_ms: u64,
    observations: u64,
    last_at: Option<Timestamp>,
    learned: Option<f64>,
    pub(crate) held_back: u64,
}

fn fresh_chunks() -> Vec<QuantileSketch> {
    (0..CHUNKS)
        .map(|_| {
            QuantileSketch::new(SKETCH_RELATIVE_ERROR, SKETCH_BUCKETS)
                .unwrap_or_else(|_| QuantileSketch::with_defaults())
        })
        .collect()
}

impl OutputBaseline {
    pub(crate) fn new(key: String) -> Self {
        Self {
            key,
            chunks: fresh_chunks(),
            progress_ms: 0,
            observations: 0,
            last_at: None,
            learned: None,
            held_back: 0,
        }
    }

    pub(crate) fn restore(
        key: String,
        entry: &LearnedEntry,
        config: &HostCalibration,
    ) -> Result<Self, Restore> {
        if entry.warmup_ms != config.warmup_millis()
            || entry.quantile.to_bits() != config.quantile.to_bits()
        {
            return Err(Restore::SettingsChanged);
        }
        let mut baseline = Self::new(key);
        baseline.progress_ms = entry.progress_ms.min(entry.warmup_ms);
        baseline.observations = entry.observations;
        match entry.learned {
            Some(value) if (0.0..=1.0).contains(&value) && entry.chunks.is_empty() => {
                baseline.learned = Some(value);
                baseline.chunks = Vec::new();
            }
            None if entry.chunks.len() == CHUNKS => {
                let mut chunks = Vec::with_capacity(CHUNKS);
                for state in &entry.chunks {
                    let sketch =
                        QuantileSketch::try_from(state.clone()).map_err(|_| Restore::Invalid)?;
                    #[allow(clippy::float_cmp)]
                    if sketch.relative_error() != SKETCH_RELATIVE_ERROR
                        || sketch.max_buckets() != SKETCH_BUCKETS
                    {
                        return Err(Restore::Invalid);
                    }
                    chunks.push(sketch);
                }
                let total: u64 = chunks.iter().map(QuantileSketch::count).sum();
                if total != entry.observations {
                    return Err(Restore::Invalid);
                }
                baseline.chunks = chunks;
            }
            _ => return Err(Restore::Invalid),
        }
        Ok(baseline)
    }

    pub(crate) const fn learned(&self) -> Option<f64> {
        self.learned
    }

    pub(crate) fn feed(&mut self, at: Timestamp, score: f64, config: &HostCalibration) {
        if self.learned.is_some() {
            return;
        }
        let step = self
            .last_at
            .map_or(0, |last| {
                u64::try_from(at.duration_since(last).as_millis()).unwrap_or(u64::MAX)
            })
            .min(config.step_cap_millis());
        self.last_at = Some(at);
        self.progress_ms = self.progress_ms.saturating_add(step);
        let warmup = config.warmup_millis();
        #[allow(clippy::cast_possible_truncation)]
        let chunk = ((u128::from(self.progress_ms) * CHUNKS as u128) / u128::from(warmup)) as usize;
        if let Some(sketch) = self.chunks.get_mut(chunk.min(CHUNKS - 1))
            && sketch.insert(score) == SketchInsert::Accepted
        {
            self.observations = self.observations.saturating_add(1);
        }
        if self.progress_ms >= warmup {
            self.finish(config.quantile, self.progress_ms >= warmup.saturating_mul(2));
        }
    }

    fn finish(&mut self, quantile: f64, extended: bool) {
        let usable: Vec<f64> = self
            .chunks
            .iter()
            .filter(|sketch| {
                sketch.count() >= MIN_CHUNK_OBSERVATIONS && sketch.guaranteed(quantile)
            })
            .filter_map(|sketch| {
                let estimate = sketch.quantile(quantile)?;
                Some((estimate * (1.0 + SKETCH_RELATIVE_ERROR)).min(sketch.max()?))
            })
            .collect();
        if usable.len() < if extended { 1 } else { 2 } {
            return;
        }
        self.learned = usable.into_iter().reduce(f64::min);
        self.chunks = Vec::new();
    }

    pub(crate) fn gate(&self, config: &HostCalibration) -> Option<f64> {
        self.learned.map(|value| value * config.margin)
    }

    pub(crate) fn entry(&self, config: &HostCalibration) -> LearnedEntry {
        LearnedEntry {
            key: self.key.clone(),
            warmup_ms: config.warmup_millis(),
            quantile: config.quantile,
            progress_ms: self.progress_ms,
            observations: self.observations,
            learned: self.learned,
            chunks: self.chunks.iter().map(QuantileSketch::state).collect(),
        }
    }

    #[allow(clippy::cast_precision_loss)]
    pub(crate) fn progress(&self, config: &HostCalibration) -> f64 {
        if self.learned.is_some() {
            return 1.0;
        }
        (self.progress_ms as f64 / config.warmup_millis() as f64).min(0.99)
    }

    pub(crate) fn elapsed_seconds(&self) -> u64 {
        self.progress_ms / 1_000
    }

    pub(crate) const fn state(&self) -> CalibrationState {
        if self.learned.is_some() { CalibrationState::Learned } else { CalibrationState::Warming }
    }

    pub(crate) const fn observations(&self) -> u64 {
        self.observations
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sysora_telemetry::Timestamp;

    use super::{
        CHUNKS, CalibrationProblem, CalibrationState, HostCalibration, LearnedEntry,
        OutputBaseline, Restore,
    };

    fn config(warmup_secs: u64) -> HostCalibration {
        HostCalibration {
            warmup: Duration::from_secs(warmup_secs),
            quantile: 0.99,
            margin: 1.0,
            interval: Duration::from_secs(10),
        }
    }

    fn at(seconds: u64) -> Timestamp {
        Timestamp::from_unix_millis(seconds * 1_000)
    }

    fn run(baseline: &mut OutputBaseline, config: &HostCalibration, scores: &[f64]) {
        for (index, score) in scores.iter().enumerate() {
            baseline.feed(at(index as u64 * 10), *score, config);
        }
    }

    #[test]
    fn the_settings_are_validated() {
        assert_eq!(config(600).validate(), Ok(()));
        assert_eq!(config(10).validate(), Err(CalibrationProblem::Warmup));
        let mut bad = config(600);
        bad.quantile = 0.5;
        assert_eq!(bad.validate(), Err(CalibrationProblem::Quantile));
        bad.quantile = 1.0;
        assert_eq!(bad.validate(), Err(CalibrationProblem::Quantile));
        bad = config(600);
        bad.margin = 0.9;
        assert_eq!(bad.validate(), Err(CalibrationProblem::Margin));
        bad.margin = f64::NAN;
        assert_eq!(bad.validate(), Err(CalibrationProblem::Margin));
    }

    #[test]
    fn a_warmup_too_short_for_the_interval_is_refused() {
        let mut short = config(300);
        short.interval = Duration::from_secs(10);
        assert_eq!(short.validate(), Err(CalibrationProblem::WarmupShort));
        short.warmup = Duration::from_secs(400);
        assert_eq!(short.validate(), Ok(()));
    }

    #[test]
    fn a_warmup_whose_quarters_stay_empty_finishes_at_twice_its_length() {
        let config = config(1_000);
        let mut baseline = OutputBaseline::new("k".to_owned());
        baseline.feed(at(0), 0.3, &config);
        for index in 1..=3 {
            baseline.feed(at(index * 10), 0.3, &config);
        }
        for index in 0..60 {
            baseline.feed(at(40 + index * 60), 0.3, &config);
        }
        assert_eq!(baseline.state(), CalibrationState::Learned);
    }

    #[test]
    fn warming_runs_until_the_warmup_has_been_observed() {
        let config = config(1_000);
        let mut baseline = OutputBaseline::new("k".to_owned());
        run(&mut baseline, &config, &vec![0.3; 50]);
        assert_eq!(baseline.state(), CalibrationState::Warming);
        assert!(baseline.progress(&config) > 0.4 && baseline.progress(&config) < 0.6);
        assert_eq!(baseline.gate(&config), None);
        run(&mut baseline, &config, &vec![0.3; 101]);
        assert_eq!(baseline.state(), CalibrationState::Learned);
        assert!((baseline.learned().unwrap() - 0.3).abs() < 0.01 * 0.3 + 1e-12);
    }

    #[test]
    fn an_incident_in_one_chunk_does_not_become_the_baseline() {
        let config = config(1_000);
        let mut baseline = OutputBaseline::new("k".to_owned());
        let mut scores = vec![0.2; 101];
        scores[10..40].fill(0.97);
        run(&mut baseline, &config, &scores);
        assert_eq!(baseline.state(), CalibrationState::Learned);
        assert!(baseline.learned().unwrap() < 0.25, "{:?}", baseline.learned());
    }

    #[test]
    fn a_level_that_fills_every_chunk_is_learned_as_normal() {
        let config = config(1_000);
        let mut baseline = OutputBaseline::new("k".to_owned());
        let scores: Vec<f64> = (0..101).map(|i| if i % 4 == 0 { 0.95 } else { 0.9 }).collect();
        run(&mut baseline, &config, &scores);
        assert!(baseline.learned().unwrap() > 0.9);
    }

    #[test]
    fn downtime_does_not_count_as_observed_time() {
        let config = config(1_000);
        let mut baseline = OutputBaseline::new("k".to_owned());
        baseline.feed(at(0), 0.3, &config);
        baseline.feed(at(100_000), 0.3, &config);
        assert_eq!(baseline.elapsed_seconds(), 60);
    }

    #[test]
    fn the_margin_scales_the_learned_quantile() {
        let mut config = config(1_000);
        config.margin = 1.5;
        let mut baseline = OutputBaseline::new("k".to_owned());
        run(&mut baseline, &config, &vec![0.4; 101]);
        assert!((baseline.gate(&config).unwrap() - 0.6).abs() < 0.01);
    }

    #[test]
    fn warming_and_learned_state_survive_a_round_trip() {
        let config = config(1_000);
        let mut baseline = OutputBaseline::new("k".to_owned());
        run(&mut baseline, &config, &[0.3; 40]);
        let entry = baseline.entry(&config);
        assert_eq!(entry.chunks.len(), CHUNKS);
        let text = serde_json::to_string(&entry).unwrap();
        let back: LearnedEntry = serde_json::from_str(&text).unwrap();
        let mut restored = OutputBaseline::restore("k".to_owned(), &back, &config).unwrap();
        assert_eq!(restored.observations(), 40);
        run(&mut restored, &config, &vec![0.3; 70]);
        assert_eq!(restored.state(), CalibrationState::Learned);
        let learned = restored.entry(&config);
        assert_eq!(learned.chunks.len(), 0);
        let again = OutputBaseline::restore("k".to_owned(), &learned, &config).unwrap();
        assert_eq!(again.learned(), restored.learned());
    }

    #[test]
    fn a_different_warmup_or_quantile_is_not_restored() {
        let config = config(1_000);
        let mut baseline = OutputBaseline::new("k".to_owned());
        run(&mut baseline, &config, &[0.3; 20]);
        let entry = baseline.entry(&config);
        let mut other = config;
        other.warmup = Duration::from_secs(2_000);
        assert_eq!(
            OutputBaseline::restore("k".to_owned(), &entry, &other).unwrap_err(),
            Restore::SettingsChanged
        );
        other = config;
        other.quantile = 0.95;
        assert_eq!(
            OutputBaseline::restore("k".to_owned(), &entry, &other).unwrap_err(),
            Restore::SettingsChanged
        );
    }

    #[test]
    fn an_inconsistent_entry_is_invalid() {
        let config = config(1_000);
        let mut baseline = OutputBaseline::new("k".to_owned());
        run(&mut baseline, &config, &[0.3; 20]);
        let good = baseline.entry(&config);
        let mut wrong_count = good.clone();
        wrong_count.observations += 1;
        let mut few_chunks = good.clone();
        few_chunks.chunks.pop();
        let mut both = good.clone();
        both.learned = Some(0.5);
        let mut out_of_range = good;
        out_of_range.chunks.clear();
        out_of_range.learned = Some(7.0);
        for entry in [wrong_count, few_chunks, both, out_of_range] {
            assert_eq!(
                OutputBaseline::restore("k".to_owned(), &entry, &config).unwrap_err(),
                Restore::Invalid
            );
        }
    }

    #[test]
    fn a_report_explains_both_states() {
        use super::CalibrationReport;
        let mut report = CalibrationReport {
            model: "nano-memory".to_owned(),
            output: String::new(),
            state: CalibrationState::Warming,
            progress: 0.31,
            warmup_seconds: 86_400,
            elapsed_seconds: 26_784,
            observations: 2_678,
            host_quantile: 0.99,
            margin: 1.0,
            pack_warning: Some(0.6),
            pack_critical: Some(0.9),
            learned: None,
            host_limit: None,
            effective_warning: None,
            effective_critical: None,
            can_alert: true,
            held_back: 0,
        };
        assert_eq!(
            report.describe(),
            "nano-memory warming 31% (26784 of 86400 s observed, 2678 readings), findings are held back"
        );
        report.state = CalibrationState::Learned;
        report.learned = Some(0.5);
        report.held_back = 12;
        assert_eq!(
            report.describe(),
            "nano-memory learned p99 0.500 (limit 0.500), pack warning 0.600, 12 held back"
        );
    }
}
