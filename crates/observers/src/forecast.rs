use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysora_event_engine::{Freshness, Series, SeriesStore, Window};
use sysora_telemetry::SeriesKey;

use crate::episodes::{Episodes, Hysteresis};
use crate::exhaustion::{Estimate, Estimator, Interval, Projection, Requirements, project};
use crate::format::{duration, number};
use crate::history::{HistoryMode, select};
use crate::rule::{
    Evaluation, Origin, Rule, RuleProblem, Selector, Skip, Span, check_finite, check_hysteresis,
    check_identity, default_clear_after, default_raise_after, observe_window, run_keyed_rule,
};
use crate::{Domain, Observer, Output, Severity, Update};

const HOUR: Duration = Duration::from_secs(3_600);

pub const MAX_LOOKBACK: Duration = Duration::from_secs(30 * 24 * 3_600);

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ForecastRule {
    pub id: String,
    pub description: String,
    pub metric: String,
    pub labels: BTreeMap<String, String>,
    pub domain: Domain,
    pub limit: f64,
    pub window: usize,
    pub min_points: usize,
    pub min_r_squared: f64,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub min_span: Duration,
    pub estimator: Estimator,
    pub history: HistoryMode,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub lookback: Duration,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub warning_within: Duration,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub critical_within: Duration,
    pub raise_after: u32,
    pub clear_after: u32,
}

impl Default for ForecastRule {
    fn default() -> Self {
        Self {
            id: String::new(),
            description: String::new(),
            metric: String::new(),
            labels: BTreeMap::new(),
            domain: Domain::Other,
            limit: 0.0,
            window: 120,
            min_points: 30,
            min_r_squared: 0.8,
            min_span: Duration::ZERO,
            estimator: Estimator::LeastSquares,
            history: HistoryMode::Raw,
            lookback: HOUR * 6,
            warning_within: HOUR * 24,
            critical_within: HOUR,
            raise_after: default_raise_after(),
            clear_after: default_clear_after(),
        }
    }
}

impl ForecastRule {
    pub fn new(
        id: impl Into<String>,
        description: impl Into<String>,
        metric: impl Into<String>,
        domain: Domain,
        limit: f64,
    ) -> Self {
        Self {
            id: id.into(),
            description: description.into(),
            metric: metric.into(),
            domain,
            limit,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn horizons(mut self, warning_within: Duration, critical_within: Duration) -> Self {
        self.warning_within = warning_within;
        self.critical_within = critical_within;
        self
    }

    #[must_use]
    pub fn labeled(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.labels.insert(key.into(), value.into());
        self
    }

    #[must_use]
    pub fn sustain(mut self, raise_after: u32, clear_after: u32) -> Self {
        self.raise_after = raise_after;
        self.clear_after = clear_after;
        self
    }

    #[must_use]
    pub fn estimated_by(mut self, estimator: Estimator) -> Self {
        self.estimator = estimator;
        self
    }

    #[must_use]
    pub fn needing_span(mut self, min_span: Duration) -> Self {
        self.min_span = min_span;
        self
    }

    #[must_use]
    pub fn reading_tiers(mut self, lookback: Duration) -> Self {
        self.history = HistoryMode::Tiered;
        self.lookback = lookback;
        self
    }

    fn severity_for(&self, seconds: f64) -> Option<Severity> {
        if seconds <= self.critical_within.as_secs_f64() {
            Some(Severity::Critical)
        } else if seconds <= self.warning_within.as_secs_f64() {
            Some(Severity::Warning)
        } else {
            None
        }
    }

    fn requirements(&self) -> Requirements {
        Requirements {
            min_points: self.min_points,
            min_span: self.min_span,
            min_r_squared: self.min_r_squared,
        }
    }

    fn evaluate(&self, key: &SeriesKey, series: &Series, update: &Update<'_>) -> Evaluation {
        match self.history {
            HistoryMode::Raw => self.evaluate_raw(series, update.freshness()),
            HistoryMode::Tiered => {
                self.evaluate_tiered(key, series, update.freshness(), update.store)
            }
        }
    }

    fn evaluate_raw(&self, series: &Series, freshness: Freshness) -> Evaluation {
        let window = match observe_window(series, self.window, self.min_points, freshness) {
            Ok(window) => window,
            Err(skip) => return Evaluation::skipped(skip),
        };
        let span = Span::observed(series, &window);
        self.judge(&window, span, None)
    }

    fn evaluate_tiered(
        &self,
        key: &SeriesKey,
        series: &Series,
        freshness: Freshness,
        store: &SeriesStore,
    ) -> Evaluation {
        let Some(latest) = series.latest() else {
            return Evaluation::skipped(Skip::Insufficient);
        };
        if freshness.is_stale(latest.at) {
            return Evaluation::skipped(Skip::Unavailable);
        }
        let Some(history) = select(store, key, latest.at, self.lookback, HistoryMode::Tiered)
        else {
            return Evaluation::skipped(Skip::Unavailable);
        };
        let span = Span::of_history(&history);
        let resolution = (history.resolution_seconds > 0).then_some(history.resolution_seconds);
        self.judge(&Window::new(history.points), span, resolution)
    }

    fn judge(&self, window: &Window, span: Option<Span>, resolution: Option<u32>) -> Evaluation {
        match project(window, self.limit, self.estimator, &self.requirements()) {
            Projection::Insufficient(_) => Evaluation::skipped(Skip::Insufficient),
            Projection::Unavailable => Evaluation::skipped(Skip::Unavailable),
            Projection::Unclear | Projection::Receding => Evaluation::quiet().within(span),
            Projection::Approaching(estimate) => {
                self.approaching(&estimate, resolution).within(span)
            }
        }
    }

    fn approaching(&self, estimate: &Estimate, resolution: Option<u32>) -> Evaluation {
        let mut evidence = vec![
            ("seconds_remaining", estimate.seconds),
            ("slope_per_second", estimate.slope_per_second),
            ("value_now", estimate.value_now),
        ];
        if let Some(seconds) = resolution {
            evidence.push(("resolution_seconds", f64::from(seconds)));
        }
        let mut summary =
            format!("will reach {} in about {}", number(self.limit), duration(estimate.seconds));
        if let Some(r_squared) = estimate.r_squared {
            evidence.push(("r_squared", r_squared));
        }
        if let Some(interval) = &estimate.interval {
            evidence.push(("earliest_seconds", interval.earliest_seconds));
            evidence.push(("latest_seconds", interval.latest_seconds));
            summary.push_str(&describe_interval(interval));
        }
        Evaluation::new(self.severity_for(estimate.seconds), summary, &evidence)
    }
}

fn describe_interval(interval: &Interval) -> String {
    format!(
        " (range {} to {}, uncalibrated)",
        duration(interval.earliest_seconds),
        duration(interval.latest_seconds)
    )
}

impl Rule for ForecastRule {
    fn id(&self) -> &str {
        &self.id
    }

    fn validate(&self) -> Result<(), RuleProblem> {
        check_identity(&self.id, &self.metric)?;
        check_hysteresis(self.raise_after, self.clear_after)?;
        check_finite("limit", self.limit)?;
        if self.min_points < 3 {
            return Err(RuleProblem::TooSmall { field: "min_points", minimum: 3 });
        }
        if self.window < self.min_points {
            return Err(RuleProblem::Smaller { field: "window", other: "min_points" });
        }
        if !(0.0..=1.0).contains(&self.min_r_squared) {
            return Err(RuleProblem::NotFinite { field: "min_r_squared" });
        }
        if self.critical_within.is_zero() {
            return Err(RuleProblem::NotPositive { field: "critical_within" });
        }
        if self.warning_within < self.critical_within {
            return Err(RuleProblem::Smaller { field: "warning_within", other: "critical_within" });
        }
        if self.lookback.is_zero() {
            return Err(RuleProblem::NotPositive { field: "lookback" });
        }
        if self.lookback > MAX_LOOKBACK {
            return Err(RuleProblem::TooLarge { field: "lookback", maximum: "30 days" });
        }
        Ok(())
    }
}

#[derive(Debug)]
struct State {
    rule: ForecastRule,
    episodes: Episodes,
}

#[derive(Debug)]
pub struct ForecastObserver {
    states: Vec<State>,
}

impl ForecastObserver {
    pub fn new(rules: Vec<ForecastRule>) -> Self {
        let states = rules
            .into_iter()
            .map(|rule| {
                let episodes = Episodes::new(Hysteresis::new(rule.raise_after, rule.clear_after));
                State { rule, episodes }
            })
            .collect();
        Self { states }
    }

    pub fn rule_count(&self) -> usize {
        self.states.len()
    }
}

impl Observer for ForecastObserver {
    fn name(&self) -> &'static str {
        "forecast"
    }

    fn observe(&mut self, update: &Update<'_>, output: &mut Output) {
        for state in &mut self.states {
            let rule = &state.rule;
            let origin = Origin {
                observer: "forecast",
                rule: &rule.id,
                description: &rule.description,
                domain: rule.domain,
            };
            let selector = Selector { metric: &rule.metric, labels: &rule.labels };
            run_keyed_rule(
                &mut state.episodes,
                &origin,
                &selector,
                update,
                output,
                |key, series, _| rule.evaluate(key, series, update),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{ForecastObserver, ForecastRule, MAX_LOOKBACK, describe_interval};
    use crate::exhaustion::{Calibration, Estimate, Interval};
    use crate::history::HistoryMode;
    use crate::rule::{Rule, RuleProblem};
    use crate::testing::{Harness, STEP_MILLIS};
    use crate::{Domain, Estimator, Finding, Phase, Severity};

    fn rule() -> ForecastRule {
        ForecastRule::new(
            "storage.fs_full_forecast",
            "Disk will fill up",
            "fs.avail_bytes",
            Domain::Storage,
            0.0,
        )
        .horizons(Duration::from_secs(3_600), Duration::from_secs(600))
        .sustain(1, 2)
    }

    fn declining(start: f64, per_round: f64, rounds: u32) -> Vec<f64> {
        (0..rounds).map(|round| start - per_round * f64::from(round)).collect()
    }

    #[test]
    fn a_flat_series_has_no_forecast() {
        let mut harness = Harness::new();
        let mut observer = ForecastObserver::new(vec![rule()]);
        assert_eq!(harness.series(&mut observer, "fs.avail_bytes", &[1_000.0; 40]), Vec::new());
    }

    #[test]
    fn a_steady_decline_towards_zero_raises_with_the_time_left() {
        let mut harness = Harness::new();
        let mut observer = ForecastObserver::new(vec![rule()]);
        let findings =
            harness.series(&mut observer, "fs.avail_bytes", &declining(3_000.0, 10.0, 40));
        assert_eq!(findings.len(), 1);
        let finding = &findings[0];
        assert_eq!(finding.phase, Phase::Raised);
        assert_eq!(finding.severity, Severity::Warning);
        let remaining = finding.evidence["seconds_remaining"];
        assert!((remaining - 2_710.0).abs() < 1.0, "remaining was {remaining}");
        assert!(finding.evidence["r_squared"] > 0.99);
        assert!(finding.summary.contains("will reach 0 in about 45m"));
    }

    #[test]
    fn a_closer_exhaustion_is_critical() {
        let mut harness = Harness::new();
        let mut observer = ForecastObserver::new(vec![rule()]);
        let findings =
            harness.series(&mut observer, "fs.avail_bytes", &declining(4_000.0, 90.0, 40));
        assert_eq!(findings[0].severity, Severity::Critical);
    }

    #[test]
    fn a_growing_series_does_not_head_towards_the_limit() {
        let mut harness = Harness::new();
        let mut observer = ForecastObserver::new(vec![rule()]);
        let growing: Vec<f64> = (0..40).map(|round| 1_000.0 + 10.0 * f64::from(round)).collect();
        assert_eq!(harness.series(&mut observer, "fs.avail_bytes", &growing), Vec::new());
    }

    #[test]
    fn a_noisy_series_below_the_fit_threshold_is_ignored() {
        let mut harness = Harness::new();
        let mut observer = ForecastObserver::new(vec![rule()]);
        let noisy: Vec<f64> =
            (0..40).map(|round| if round % 2 == 0 { 9_000.0 } else { 1_000.0 }).collect();
        assert_eq!(harness.series(&mut observer, "fs.avail_bytes", &noisy), Vec::new());
    }

    #[test]
    fn a_decline_that_flattens_clears_the_finding() {
        let mut harness = Harness::new();
        let mut observer = ForecastObserver::new(vec![rule().sustain(1, 1)]);
        let mut values = declining(3_000.0, 10.0, 40);
        values.extend(std::iter::repeat_n(2_610.0, 130));
        let findings = harness.series(&mut observer, "fs.avail_bytes", &values);
        let phases: Vec<Phase> = findings.iter().map(|finding| finding.phase).collect();
        assert_eq!(phases.first(), Some(&Phase::Raised));
        assert_eq!(phases.last(), Some(&Phase::Cleared));
    }

    #[test]
    fn a_raised_forecast_names_the_window_the_trend_was_fitted_on() {
        let mut harness = Harness::new();
        let mut observer = ForecastObserver::new(vec![rule()]);
        let findings =
            harness.series(&mut observer, "fs.avail_bytes", &declining(3_000.0, 10.0, 40));
        let finding = &findings[0];
        assert_eq!(finding.windows.len(), 1);
        let window = &finding.windows[0];
        assert_eq!(window.subject.metric, "fs.avail_bytes");
        assert_eq!(window.points, 30);
        assert_eq!(window.to, finding.at);
        assert_eq!(window.from.as_unix_millis(), finding.at.as_unix_millis() - 29 * STEP_MILLIS);
        assert_eq!(window.bounded_by, None);
    }

    #[test]
    fn a_cleared_forecast_still_names_the_window_that_ended_it() {
        let mut harness = Harness::new();
        let mut observer = ForecastObserver::new(vec![rule().sustain(1, 1)]);
        let mut values = declining(3_000.0, 10.0, 40);
        values.extend(std::iter::repeat_n(2_610.0, 130));
        let findings = harness.series(&mut observer, "fs.avail_bytes", &values);
        let cleared = findings.last().unwrap();
        assert_eq!(cleared.phase, Phase::Cleared);
        assert_eq!(cleared.windows.len(), 1);
        assert_eq!(cleared.windows[0].to, cleared.at);
    }

    fn wobbling_decline(rounds: u32) -> Vec<f64> {
        (0..rounds)
            .map(|round| 3_000.0 - 10.0 * f64::from(round) + f64::from(round % 5) * 4.0)
            .collect()
    }

    #[test]
    fn the_default_estimator_is_the_least_squares_line_without_a_range() {
        assert_eq!(rule().estimator, Estimator::LeastSquares);
        let mut harness = Harness::new();
        let mut observer = ForecastObserver::new(vec![rule()]);
        let findings =
            harness.series(&mut observer, "fs.avail_bytes", &declining(3_000.0, 10.0, 40));
        let evidence = &findings[0].evidence;
        assert!(evidence.contains_key("r_squared"));
        assert!(!evidence.contains_key("earliest_seconds"));
        assert!(!evidence.contains_key("latest_seconds"));
        assert!(!findings[0].summary.contains("uncalibrated"));
    }

    #[test]
    fn the_robust_estimator_raises_with_a_range_that_is_labeled_uncalibrated() {
        let mut harness = Harness::new();
        let mut observer =
            ForecastObserver::new(vec![rule().estimated_by(Estimator::Robust).sustain(1, 2)]);
        let findings = harness.series(&mut observer, "fs.avail_bytes", &wobbling_decline(60));
        let finding = findings.first().unwrap();
        assert_eq!(finding.phase, Phase::Raised);
        let evidence = &finding.evidence;
        assert!(evidence["earliest_seconds"] <= evidence["seconds_remaining"]);
        assert!(evidence["latest_seconds"] >= evidence["seconds_remaining"]);
        assert!(!evidence.contains_key("r_squared"));
        assert!(finding.summary.contains("uncalibrated"), "{}", finding.summary);
        assert!(!finding.summary.contains('%'), "{}", finding.summary);
    }

    #[test]
    fn the_range_is_written_with_both_edges_and_the_word_uncalibrated() {
        let interval = Interval {
            earliest_seconds: 4_800.0,
            latest_seconds: 7_500.0,
            calibration: Calibration::Uncalibrated,
        };
        assert_eq!(describe_interval(&interval), " (range 1h 20m to 2h 5m, uncalibrated)");
    }

    #[test]
    fn the_severity_follows_the_estimate_and_not_the_early_edge_of_the_range() {
        let estimate = |seconds: f64, earliest_seconds: f64| Estimate {
            seconds,
            slope_per_second: -1.0,
            value_now: 100.0,
            points: 60,
            span_seconds: 600.0,
            r_squared: None,
            interval: Some(Interval {
                earliest_seconds,
                latest_seconds: seconds * 2.0,
                calibration: Calibration::Uncalibrated,
            }),
        };
        let rule = rule();
        assert_eq!(rule.approaching(&estimate(7_200.0, 300.0), None).severity, None);
        assert_eq!(
            rule.approaching(&estimate(3_000.0, 300.0), None).severity,
            Some(Severity::Warning)
        );
        assert_eq!(
            rule.approaching(&estimate(500.0, 100.0), None).severity,
            Some(Severity::Critical)
        );
        let reading = rule.approaching(&estimate(3_000.0, 300.0), None).reading.unwrap();
        assert_eq!(reading.evidence["earliest_seconds"], 300.0);
        assert_eq!(reading.evidence["latest_seconds"], 6_000.0);
        assert!(reading.detail.starts_with("will reach 0 in about 50m (range 5m to 1h 40m"));
    }

    #[test]
    fn a_rule_that_needs_a_span_counts_a_shorter_history_as_insufficient() {
        let mut harness = Harness::new();
        let mut observer = ForecastObserver::new(vec![
            rule().estimated_by(Estimator::Robust).needing_span(Duration::from_secs(600)),
        ]);
        let mut insufficient = 0;
        let mut evaluated = 0;
        for value in wobbling_decline(80) {
            let outcomes = harness.round(&mut observer, &[("fs.avail_bytes", value)]).outcomes();
            insufficient += outcomes.insufficient;
            evaluated += outcomes.evaluated;
        }
        assert!(insufficient >= 30, "{insufficient}");
        assert!(evaluated >= 10, "{evaluated}");
    }

    #[test]
    fn a_span_that_the_history_never_reaches_never_forecasts() {
        let mut harness = Harness::new();
        let mut observer = ForecastObserver::new(vec![
            rule().estimated_by(Estimator::Robust).needing_span(Duration::from_secs(86_400)),
        ]);
        let findings = harness.series(&mut observer, "fs.avail_bytes", &wobbling_decline(120));
        assert_eq!(findings, Vec::new());
    }

    #[test]
    fn the_estimator_and_the_span_parse_from_toml_and_default_when_absent() {
        let rule: ForecastRule = toml::from_str(
            r#"
id = "storage.inodes"
description = "Inodes will run out"
metric = "fs.inodes_used_percent"
domain = "storage"
limit = 100.0
estimator = "robust"
min_span = "30m"
"#,
        )
        .unwrap();
        assert_eq!(rule.estimator, Estimator::Robust);
        assert_eq!(rule.min_span, Duration::from_secs(1_800));
        let plain: ForecastRule =
            toml::from_str("id = \"a.b\"\nmetric = \"fs.used_percent\"\nlimit = 100.0\n").unwrap();
        assert_eq!(plain.estimator, Estimator::LeastSquares);
        assert_eq!(plain.min_span, Duration::ZERO);
        assert!(toml::from_str::<ForecastRule>("id = \"a.b\"\nestimator = \"magic\"\n").is_err());
    }

    #[test]
    fn validation_catches_misconfigured_rules() {
        assert!(rule().validate().is_ok());

        let mut invalid = rule();
        invalid.limit = f64::INFINITY;
        assert_eq!(invalid.validate(), Err(RuleProblem::NotFinite { field: "limit" }));

        let mut invalid = rule();
        invalid.critical_within = Duration::ZERO;
        assert_eq!(invalid.validate(), Err(RuleProblem::NotPositive { field: "critical_within" }));

        let mut invalid = rule();
        invalid.warning_within = Duration::from_secs(5);
        assert_eq!(
            invalid.validate(),
            Err(RuleProblem::Smaller { field: "warning_within", other: "critical_within" })
        );

        let mut invalid = rule();
        invalid.min_r_squared = 1.5;
        assert_eq!(invalid.validate(), Err(RuleProblem::NotFinite { field: "min_r_squared" }));
    }

    #[test]
    fn horizons_parse_from_human_durations() {
        let rule: ForecastRule = toml::from_str(
            r#"
id = "storage.inodes"
description = "Inodes will run out"
metric = "fs.inodes_used_percent"
domain = "storage"
limit = 100.0
warning_within = "12h"
critical_within = "30m"
"#,
        )
        .unwrap();
        assert_eq!(rule.warning_within, Duration::from_secs(12 * 3_600));
        assert_eq!(rule.critical_within, Duration::from_secs(1_800));
        assert!(rule.validate().is_ok());
    }

    fn tiered_rule(lookback: Duration) -> ForecastRule {
        let mut rule = ForecastRule::new(
            "storage.fs_full_forecast",
            "Disk will fill up",
            "fs.avail_bytes",
            Domain::Storage,
            0.0,
        )
        .horizons(Duration::from_secs(11 * 3_600), Duration::from_secs(3_600))
        .sustain(1, 1)
        .reading_tiers(lookback)
        .estimated_by(Estimator::Robust);
        rule.min_points = 30;
        rule
    }

    fn filling() -> Vec<f64> {
        declining(5.0e7, 10_000.0, 1_080)
    }

    fn truth_at(finding: &Finding) -> f64 {
        let round = (finding.at.as_unix_millis() - 1_000_000) / 10_000;
        (5.0e7 - 10_000.0 * f64::from(u32::try_from(round).unwrap())) / 1_000.0
    }

    #[test]
    fn a_tiered_rule_reads_the_minute_tier_when_the_raw_ring_is_too_short() {
        let mut harness = Harness::tiered(&["fs.avail_bytes"]);
        let mut observer = ForecastObserver::new(vec![tiered_rule(Duration::from_secs(7_200))]);
        let findings = harness.series(&mut observer, "fs.avail_bytes", &filling());
        assert_eq!(findings.len(), 1);
        let finding = &findings[0];
        assert_eq!(finding.phase, Phase::Raised);
        assert_eq!(finding.evidence["resolution_seconds"], 60.0);
        let truth = truth_at(finding);
        let remaining = finding.evidence["seconds_remaining"];
        assert!((remaining - truth).abs() / truth < 0.02, "{remaining} against {truth}");
        let window = &finding.windows[0];
        assert!((115..=122).contains(&window.points), "{} points", window.points);
    }

    #[test]
    fn a_tiered_rule_with_a_lookback_the_raw_ring_covers_reads_the_raw_points() {
        let mut harness = Harness::tiered(&["fs.avail_bytes"]);
        let mut observer = ForecastObserver::new(vec![tiered_rule(Duration::from_secs(600))]);
        let findings = harness.series(&mut observer, "fs.avail_bytes", &filling());
        assert_eq!(findings.len(), 1);
        assert!(!findings[0].evidence.contains_key("resolution_seconds"));
        assert!((59..=62).contains(&findings[0].windows[0].points));
        let truth = truth_at(&findings[0]);
        let remaining = findings[0].evidence["seconds_remaining"];
        assert!((remaining - truth).abs() / truth < 0.01, "{remaining} against {truth}");
    }

    #[test]
    fn a_tiered_rule_without_tiers_falls_back_to_the_raw_points() {
        let mut harness = Harness::new();
        let mut observer = ForecastObserver::new(vec![tiered_rule(Duration::from_secs(7_200))]);
        let findings = harness.series(&mut observer, "fs.avail_bytes", &filling());
        assert_eq!(findings.len(), 1);
        assert!(!findings[0].evidence.contains_key("resolution_seconds"));
        assert_eq!(findings[0].windows[0].points, 512);
    }

    #[test]
    fn a_tiered_rule_is_quiet_on_a_flat_day() {
        let mut harness = Harness::tiered(&["fs.avail_bytes"]);
        let mut observer = ForecastObserver::new(vec![tiered_rule(Duration::from_secs(7_200))]);
        let findings = harness.series(&mut observer, "fs.avail_bytes", &[2.0e9; 1_080]);
        assert_eq!(findings, Vec::new());
    }

    #[test]
    fn a_damped_rule_reads_the_tier_like_the_other_estimators() {
        let rule = || tiered_rule(Duration::from_secs(7_200)).estimated_by(Estimator::Damped);
        let mut harness = Harness::tiered(&["fs.avail_bytes"]);
        let mut observer = ForecastObserver::new(vec![rule()]);
        let steep = declining(1.319e7, 10_000.0, 1_080);
        let findings = harness.series(&mut observer, "fs.avail_bytes", &steep);
        let raised: Vec<_> =
            findings.iter().filter(|finding| finding.phase == Phase::Raised).collect();
        assert_ne!(raised.len(), 0);
        for finding in raised {
            assert_eq!(finding.evidence["resolution_seconds"], 60.0);
        }
        let mut calm = Harness::tiered(&["fs.avail_bytes"]);
        let mut observer = ForecastObserver::new(vec![rule()]);
        assert_eq!(calm.series(&mut observer, "fs.avail_bytes", &[2.0e9; 1_080]), Vec::new());
    }

    #[test]
    fn the_history_and_lookback_parse_and_are_validated() {
        let rule: ForecastRule = toml::from_str(
            r#"
id = "storage.fs"
metric = "fs.avail_bytes"
limit = 0.0
history = "tiered"
lookback = "12h"
estimator = "damped"
"#,
        )
        .unwrap();
        assert_eq!(rule.history, HistoryMode::Tiered);
        assert_eq!(rule.lookback, Duration::from_secs(12 * 3_600));
        assert_eq!(rule.estimator, Estimator::Damped);
        assert!(rule.validate().is_ok());
        assert_eq!(ForecastRule::default().history, HistoryMode::Raw);
        assert_eq!(ForecastRule::default().lookback, Duration::from_secs(6 * 3_600));

        let mut empty = rule.clone();
        empty.lookback = Duration::ZERO;
        assert_eq!(empty.validate(), Err(RuleProblem::NotPositive { field: "lookback" }));
        let mut long = rule;
        long.lookback = MAX_LOOKBACK + Duration::from_secs(1);
        assert_eq!(
            long.validate(),
            Err(RuleProblem::TooLarge { field: "lookback", maximum: "30 days" })
        );
        assert!(toml::from_str::<ForecastRule>("history = \"hourly\"").is_err());
    }
}
