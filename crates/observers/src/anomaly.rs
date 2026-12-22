use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sysora_event_engine::{Freshness, Series};

use crate::baseline::{Baseline, Direction};
use crate::episodes::{Episodes, Hysteresis};
use crate::format::number;
use crate::rule::{
    Evaluation, Origin, Rule, RuleProblem, Selector, Skip, Span, check_hysteresis, check_identity,
    check_positive, default_clear_after, default_raise_after, observe_window, run_rule,
};
use crate::{Domain, Observer, Output, Severity, Update};

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AnomalyRule {
    pub id: String,
    pub description: String,
    pub metric: String,
    pub labels: BTreeMap<String, String>,
    pub domain: Domain,
    pub window: usize,
    pub min_points: usize,
    pub warning_z: f64,
    pub critical_z: f64,
    pub direction: Direction,
    pub min_scale: f64,
    pub raise_after: u32,
    pub clear_after: u32,
}

impl Default for AnomalyRule {
    fn default() -> Self {
        Self {
            id: String::new(),
            description: String::new(),
            metric: String::new(),
            labels: BTreeMap::new(),
            domain: Domain::Other,
            window: 60,
            min_points: 30,
            warning_z: 6.0,
            critical_z: 12.0,
            direction: Direction::Up,
            min_scale: 1.0,
            raise_after: default_raise_after(),
            clear_after: default_clear_after(),
        }
    }
}

impl AnomalyRule {
    pub fn new(
        id: impl Into<String>,
        description: impl Into<String>,
        metric: impl Into<String>,
        domain: Domain,
    ) -> Self {
        Self {
            id: id.into(),
            description: description.into(),
            metric: metric.into(),
            domain,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn scale(mut self, min_scale: f64) -> Self {
        self.min_scale = min_scale;
        self
    }

    #[must_use]
    pub fn direction(mut self, direction: Direction) -> Self {
        self.direction = direction;
        self
    }

    #[must_use]
    pub fn deviations(mut self, warning: f64, critical: f64) -> Self {
        self.warning_z = warning;
        self.critical_z = critical;
        self
    }

    #[must_use]
    pub fn sustain(mut self, raise_after: u32, clear_after: u32) -> Self {
        self.raise_after = raise_after;
        self.clear_after = clear_after;
        self
    }

    fn severity_for(&self, deviation: f64) -> Option<Severity> {
        if deviation >= self.critical_z {
            Some(Severity::Critical)
        } else if deviation >= self.warning_z {
            Some(Severity::Warning)
        } else {
            None
        }
    }

    fn evaluate(&self, series: &Series, freshness: Freshness) -> Evaluation {
        let window = match observe_window(
            series,
            self.window.saturating_add(1),
            self.min_points.saturating_add(1),
            freshness,
        ) {
            Ok(window) => window,
            Err(skip) => return Evaluation::skipped(skip),
        };
        let Some((current, history)) = window.points().split_last() else {
            return Evaluation::skipped(Skip::Insufficient);
        };
        let Some(baseline) = Baseline::of(history, self.min_scale) else {
            return Evaluation::skipped(Skip::Unavailable);
        };
        let deviation = self.direction.apply(baseline.deviation(current.value));
        Evaluation::new(
            self.severity_for(deviation),
            format!(
                "is {}, {} deviations {} the baseline of {}",
                number(current.value),
                number(deviation.abs()),
                self.direction.word(),
                number(baseline.median)
            ),
            &[
                ("value", current.value),
                ("baseline", baseline.median),
                ("scale", baseline.scale),
                ("deviations", deviation),
            ],
        )
        .within(Span::observed(series, &window))
    }
}

impl Rule for AnomalyRule {
    fn id(&self) -> &str {
        &self.id
    }

    fn validate(&self) -> Result<(), RuleProblem> {
        check_identity(&self.id, &self.metric)?;
        check_hysteresis(self.raise_after, self.clear_after)?;
        if self.min_points < 3 {
            return Err(RuleProblem::TooSmall { field: "min_points", minimum: 3 });
        }
        if self.window < self.min_points {
            return Err(RuleProblem::Smaller { field: "window", other: "min_points" });
        }
        check_positive("warning_z", self.warning_z)?;
        check_positive("critical_z", self.critical_z)?;
        check_positive("min_scale", self.min_scale)?;
        if self.critical_z < self.warning_z {
            return Err(RuleProblem::Smaller { field: "critical_z", other: "warning_z" });
        }
        Ok(())
    }
}

#[derive(Debug)]
struct State {
    rule: AnomalyRule,
    episodes: Episodes,
}

#[derive(Debug)]
pub struct AnomalyObserver {
    states: Vec<State>,
}

impl AnomalyObserver {
    pub fn new(rules: Vec<AnomalyRule>) -> Self {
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

impl Observer for AnomalyObserver {
    fn name(&self) -> &'static str {
        "anomaly"
    }

    fn observe(&mut self, update: &Update<'_>, output: &mut Output) {
        for state in &mut self.states {
            let rule = &state.rule;
            let origin = Origin {
                observer: "anomaly",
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
    use sysora_event_engine::{GapReason, Interruption};
    use sysora_telemetry::SeriesKey;

    use super::{AnomalyObserver, AnomalyRule};
    use crate::baseline::Direction;
    use crate::rule::{Rule, RuleProblem};
    use crate::testing::{Harness, STEP_MILLIS};
    use crate::{Domain, Phase, Severity};

    fn latency_rule() -> AnomalyRule {
        AnomalyRule::new("storage.latency", "Disk latency spiked", "disk.latency", Domain::Storage)
            .scale(0.001)
            .deviations(6.0, 12.0)
            .sustain(2, 2)
    }

    fn steady_history() -> Vec<f64> {
        (0..40).map(|index| 0.010 + 0.001 * f64::from(index % 3)).collect()
    }

    #[test]
    fn needs_enough_history_before_it_judges() {
        let mut harness = Harness::new();
        let mut observer = AnomalyObserver::new(vec![latency_rule()]);
        let findings = harness.series(&mut observer, "disk.latency", &[0.01, 0.01, 5.0, 5.0, 5.0]);
        assert_eq!(findings, Vec::new());
    }

    #[test]
    fn a_short_history_is_counted_as_insufficient() {
        let mut harness = Harness::new();
        let mut observer = AnomalyObserver::new(vec![latency_rule()]);
        let mut insufficient = 0;
        for value in [0.01, 0.01, 5.0, 5.0, 5.0] {
            let output = harness.round(&mut observer, &[("disk.latency", value)]);
            assert_eq!(output.findings().len(), 0);
            insufficient += output.outcomes().insufficient;
        }
        assert_eq!(insufficient, 5);
    }

    #[test]
    fn an_interruption_restarts_the_baseline() {
        let mut harness = Harness::new();
        let mut observer = AnomalyObserver::new(vec![latency_rule()]);
        harness.series(&mut observer, "disk.latency", &steady_history());
        harness.store.interrupt(
            &SeriesKey::bare("disk.latency"),
            harness.at,
            GapReason::CounterReset,
        );
        let mut insufficient = 0;
        for _ in 0..3 {
            let output = harness.round(&mut observer, &[("disk.latency", 0.5)]);
            assert_eq!(output.findings().len(), 0);
            insufficient += output.outcomes().insufficient;
        }
        assert_eq!(insufficient, 3);
    }

    #[test]
    fn ordinary_variation_is_not_an_anomaly() {
        let mut harness = Harness::new();
        let mut observer = AnomalyObserver::new(vec![latency_rule()]);
        let mut values = steady_history();
        values.extend([0.011, 0.012, 0.010, 0.013]);
        assert_eq!(harness.series(&mut observer, "disk.latency", &values), Vec::new());
    }

    #[test]
    fn a_sustained_spike_raises_and_recovery_clears() {
        let mut harness = Harness::new();
        let mut observer = AnomalyObserver::new(vec![latency_rule()]);
        let mut values = steady_history();
        values.extend([0.5, 0.5]);
        values.extend([0.010, 0.010, 0.010]);
        let findings = harness.series(&mut observer, "disk.latency", &values);
        assert_ne!(findings, Vec::new());
        assert_eq!(findings[0].phase, Phase::Raised);
        assert_eq!(findings[0].severity, Severity::Critical);
        assert!(findings[0].evidence["deviations"] > 12.0);
        assert!(findings[0].summary.contains("deviations above the baseline"));
    }

    #[test]
    fn a_raised_anomaly_names_the_window_that_defined_the_baseline() {
        let mut harness = Harness::new();
        let mut observer = AnomalyObserver::new(vec![latency_rule()]);
        let mut values = steady_history();
        values.extend([0.5, 0.5]);
        let findings = harness.series(&mut observer, "disk.latency", &values);
        let finding = &findings[0];
        assert_eq!(finding.windows.len(), 1);
        let window = &finding.windows[0];
        assert_eq!(window.subject.metric, "disk.latency");
        assert_eq!(window.points, 42);
        assert_eq!(window.to, finding.at);
        assert_eq!(window.from.as_unix_millis(), finding.at.as_unix_millis() - 41 * STEP_MILLIS);
        assert_eq!(window.bounded_by, None);
    }

    #[test]
    fn a_window_cut_short_by_an_interruption_names_it() {
        let mut harness = Harness::new();
        let mut observer = AnomalyObserver::new(vec![latency_rule()]);
        harness.series(&mut observer, "disk.latency", &steady_history());
        let interrupted_at = harness.at;
        harness.store.interrupt(
            &SeriesKey::bare("disk.latency"),
            interrupted_at,
            GapReason::CounterReset,
        );
        let mut values: Vec<f64> = steady_history().into_iter().take(31).collect();
        values.extend([0.5, 0.5]);
        let findings = harness.series(&mut observer, "disk.latency", &values);
        let finding = &findings[0];
        assert_eq!(finding.phase, Phase::Raised);
        let window = &finding.windows[0];
        assert_eq!(window.points, 33);
        assert_eq!(window.from, interrupted_at);
        assert_eq!(
            window.bounded_by,
            Some(Interruption { at: interrupted_at, reason: GapReason::CounterReset })
        );
    }

    #[test]
    fn a_single_blip_does_not_raise_with_sustain_two() {
        let mut harness = Harness::new();
        let mut observer = AnomalyObserver::new(vec![latency_rule()]);
        let mut values = steady_history();
        values.extend([0.5, 0.010, 0.010]);
        assert_eq!(harness.series(&mut observer, "disk.latency", &values), Vec::new());
    }

    #[test]
    fn drops_are_ignored_when_watching_upward() {
        let mut harness = Harness::new();
        let mut observer = AnomalyObserver::new(vec![latency_rule()]);
        let mut values: Vec<f64> = steady_history().iter().map(|value| value + 1.0).collect();
        values.extend([0.0, 0.0, 0.0]);
        assert_eq!(harness.series(&mut observer, "disk.latency", &values), Vec::new());
    }

    #[test]
    fn drops_are_flagged_when_watching_downward() {
        let rule = latency_rule().direction(Direction::Down);
        let mut harness = Harness::new();
        let mut observer = AnomalyObserver::new(vec![rule]);
        let mut values: Vec<f64> = steady_history().iter().map(|value| value + 1.0).collect();
        values.extend([0.0, 0.0, 0.0]);
        let findings = harness.series(&mut observer, "disk.latency", &values);
        assert_eq!(findings[0].phase, Phase::Raised);
    }

    #[test]
    fn validation_catches_misconfigured_rules() {
        assert!(latency_rule().validate().is_ok());

        let mut rule = latency_rule();
        rule.min_points = 2;
        assert_eq!(rule.validate(), Err(RuleProblem::TooSmall { field: "min_points", minimum: 3 }));

        let mut rule = latency_rule();
        rule.window = 10;
        assert_eq!(
            rule.validate(),
            Err(RuleProblem::Smaller { field: "window", other: "min_points" })
        );

        let mut rule = latency_rule();
        rule.critical_z = 1.0;
        assert_eq!(
            rule.validate(),
            Err(RuleProblem::Smaller { field: "critical_z", other: "warning_z" })
        );

        let mut rule = latency_rule();
        rule.min_scale = 0.0;
        assert_eq!(rule.validate(), Err(RuleProblem::NotPositive { field: "min_scale" }));

        assert_eq!(AnomalyRule::default().validate(), Err(RuleProblem::EmptyId));
    }

    #[test]
    fn rules_parse_from_toml_with_statistical_defaults() {
        let rule: AnomalyRule = toml::from_str(
            r#"
id = "net.retransmits"
description = "TCP retransmits spiked"
metric = "net.tcp_retransmit_percent"
domain = "network"
min_scale = 0.5
"#,
        )
        .unwrap();
        assert_eq!(rule.window, 60);
        assert_eq!(rule.direction, Direction::Up);
        assert!(rule.validate().is_ok());
    }
}
