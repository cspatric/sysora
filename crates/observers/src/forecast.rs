use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysora_event_engine::{Freshness, Series};

use crate::episodes::{Episodes, Hysteresis};
use crate::format::{duration, number};
use crate::rule::{
    Evaluation, Origin, Rule, RuleProblem, Selector, Skip, Span, check_finite, check_hysteresis,
    check_identity, default_clear_after, default_raise_after, observe_window, run_rule,
};
use crate::{Domain, Observer, Output, Severity, Update};

const HOUR: Duration = Duration::from_secs(3_600);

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

    fn severity_for(&self, seconds: f64) -> Option<Severity> {
        if seconds <= self.critical_within.as_secs_f64() {
            Some(Severity::Critical)
        } else if seconds <= self.warning_within.as_secs_f64() {
            Some(Severity::Warning)
        } else {
            None
        }
    }

    fn evaluate(&self, series: &Series, freshness: Freshness) -> Evaluation {
        let window = match observe_window(series, self.window, self.min_points, freshness) {
            Ok(window) => window,
            Err(skip) => return Evaluation::skipped(skip),
        };
        let span = Span::observed(series, &window);
        let Some(trend) = window.trend() else {
            return Evaluation::skipped(Skip::Unavailable);
        };
        if trend.r_squared < self.min_r_squared {
            return Evaluation::quiet().within(span);
        }
        let Some(seconds) = trend.seconds_until(self.limit) else {
            return Evaluation::quiet().within(span);
        };
        Evaluation::new(
            self.severity_for(seconds),
            format!("will reach {} in about {}", number(self.limit), duration(seconds)),
            &[
                ("seconds_remaining", seconds),
                ("slope_per_second", trend.slope_per_second),
                ("r_squared", trend.r_squared),
                ("value_now", trend.value_now),
            ],
        )
        .within(span)
    }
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
            run_rule(&mut state.episodes, &origin, &selector, update, output, |series, _| {
                rule.evaluate(series, update.freshness())
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{ForecastObserver, ForecastRule};
    use crate::rule::{Rule, RuleProblem};
    use crate::testing::{Harness, STEP_MILLIS};
    use crate::{Domain, Phase, Severity};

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
}
