use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sysora_event_engine::{Freshness, Point, Series};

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
pub struct ShiftRule {
    pub id: String,
    pub description: String,
    pub metric: String,
    pub labels: BTreeMap<String, String>,
    pub domain: Domain,
    pub baseline: usize,
    pub recent: usize,
    pub drift: f64,
    pub warning_h: f64,
    pub critical_h: f64,
    pub direction: Direction,
    pub min_scale: f64,
    pub raise_after: u32,
    pub clear_after: u32,
}

impl Default for ShiftRule {
    fn default() -> Self {
        Self {
            id: String::new(),
            description: String::new(),
            metric: String::new(),
            labels: BTreeMap::new(),
            domain: Domain::Other,
            baseline: 60,
            recent: 12,
            drift: 0.5,
            warning_h: 8.0,
            critical_h: 16.0,
            direction: Direction::Up,
            min_scale: 1.0,
            raise_after: default_raise_after(),
            clear_after: default_clear_after(),
        }
    }
}

impl ShiftRule {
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
    pub fn sustain(mut self, raise_after: u32, clear_after: u32) -> Self {
        self.raise_after = raise_after;
        self.clear_after = clear_after;
        self
    }

    fn severity_for(&self, statistic: f64) -> Option<Severity> {
        if statistic >= self.critical_h {
            Some(Severity::Critical)
        } else if statistic >= self.warning_h {
            Some(Severity::Warning)
        } else {
            None
        }
    }

    fn statistic(&self, recent: &[Point], baseline: &Baseline) -> f64 {
        let (mut upper, mut lower) = (0.0_f64, 0.0_f64);
        for point in recent {
            let deviation = baseline.deviation(point.value);
            upper = (upper + deviation - self.drift).max(0.0);
            lower = (lower - deviation - self.drift).max(0.0);
        }
        match self.direction {
            Direction::Up => upper,
            Direction::Down => lower,
            Direction::Both => upper.max(lower),
        }
    }

    fn evaluate(&self, series: &Series, freshness: Freshness) -> Evaluation {
        let needed = self.baseline.saturating_add(self.recent);
        let window = match observe_window(series, needed, needed, freshness) {
            Ok(window) => window,
            Err(skip) => return Evaluation::skipped(skip),
        };
        let points = window.points();
        let (history, recent) = points.split_at(points.len() - self.recent);
        let Some(baseline) = Baseline::of(history, self.min_scale) else {
            return Evaluation::skipped(Skip::Unavailable);
        };
        let statistic = self.statistic(recent, &baseline);
        let recent_mean = recent.iter().map(|point| point.value).sum::<f64>()
            / sysora_telemetry::count_as_f64(recent.len());
        Evaluation::new(
            self.severity_for(statistic),
            format!(
                "has shifted {} its baseline of {} to around {}",
                self.direction.word(),
                number(baseline.median),
                number(recent_mean)
            ),
            &[
                ("cusum", statistic),
                ("baseline", baseline.median),
                ("scale", baseline.scale),
                ("recent_mean", recent_mean),
            ],
        )
        .within(Span::observed(series, &window))
    }
}

impl Rule for ShiftRule {
    fn id(&self) -> &str {
        &self.id
    }

    fn validate(&self) -> Result<(), RuleProblem> {
        check_identity(&self.id, &self.metric)?;
        check_hysteresis(self.raise_after, self.clear_after)?;
        if self.baseline < 10 {
            return Err(RuleProblem::TooSmall { field: "baseline", minimum: 10 });
        }
        if self.recent < 2 {
            return Err(RuleProblem::TooSmall { field: "recent", minimum: 2 });
        }
        check_positive("warning_h", self.warning_h)?;
        check_positive("critical_h", self.critical_h)?;
        check_positive("min_scale", self.min_scale)?;
        if !self.drift.is_finite() || self.drift < 0.0 {
            return Err(RuleProblem::NotFinite { field: "drift" });
        }
        if self.critical_h < self.warning_h {
            return Err(RuleProblem::Smaller { field: "critical_h", other: "warning_h" });
        }
        Ok(())
    }
}

#[derive(Debug)]
struct State {
    rule: ShiftRule,
    episodes: Episodes,
}

#[derive(Debug)]
pub struct ShiftObserver {
    states: Vec<State>,
}

impl ShiftObserver {
    pub fn new(rules: Vec<ShiftRule>) -> Self {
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

impl Observer for ShiftObserver {
    fn name(&self) -> &'static str {
        "shift"
    }

    fn observe(&mut self, update: &Update<'_>, output: &mut Output) {
        for state in &mut self.states {
            let rule = &state.rule;
            let origin = Origin {
                observer: "shift",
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
    use super::{ShiftObserver, ShiftRule};
    use crate::baseline::Direction;
    use crate::rule::{Rule, RuleProblem};
    use crate::testing::{Harness, STEP_MILLIS};
    use crate::{Domain, Phase};

    fn rule() -> ShiftRule {
        ShiftRule::new("cpu.shift", "CPU level shifted", "cpu.level", Domain::Cpu)
            .scale(1.0)
            .sustain(1, 2)
    }

    fn baseline_values() -> Vec<f64> {
        (0..70).map(|index| 20.0 + f64::from(index % 5) * 0.5).collect()
    }

    #[test]
    fn a_stable_level_never_alarms() {
        let mut harness = Harness::new();
        let mut observer = ShiftObserver::new(vec![rule()]);
        assert_eq!(harness.series(&mut observer, "cpu.level", &baseline_values()), Vec::new());
    }

    #[test]
    fn a_small_sustained_increase_is_detected() {
        let mut harness = Harness::new();
        let mut observer = ShiftObserver::new(vec![rule()]);
        let mut values = baseline_values();
        values.extend(std::iter::repeat_n(22.5, 14));
        let findings = harness.series(&mut observer, "cpu.level", &values);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].phase, Phase::Raised);
        assert!(findings[0].evidence["cusum"] >= 8.0);
        assert!(findings[0].summary.contains("has shifted above its baseline"));
    }

    #[test]
    fn a_raised_shift_names_the_baseline_and_the_recent_points_as_one_window() {
        let mut harness = Harness::new();
        let mut observer = ShiftObserver::new(vec![rule()]);
        let mut values = baseline_values();
        values.extend(std::iter::repeat_n(22.5, 14));
        let findings = harness.series(&mut observer, "cpu.level", &values);
        let finding = &findings[0];
        assert_eq!(finding.windows.len(), 1);
        let window = &finding.windows[0];
        assert_eq!(window.subject.metric, "cpu.level");
        assert_eq!(window.points, 72);
        assert_eq!(window.to, finding.at);
        assert_eq!(window.from.as_unix_millis(), finding.at.as_unix_millis() - 71 * STEP_MILLIS);
        assert_eq!(window.bounded_by, None);
    }

    #[test]
    fn a_decrease_is_ignored_when_watching_upward_and_found_when_watching_down() {
        let mut values = baseline_values();
        values.extend(std::iter::repeat_n(19.5, 14));

        let mut harness = Harness::new();
        let mut upward = ShiftObserver::new(vec![rule()]);
        assert_eq!(harness.series(&mut upward, "cpu.level", &values), Vec::new());

        let mut harness = Harness::new();
        let mut downward = ShiftObserver::new(vec![rule().direction(Direction::Down)]);
        assert_eq!(harness.series(&mut downward, "cpu.level", &values).len(), 1);
    }

    #[test]
    fn validation_catches_misconfigured_rules() {
        assert!(rule().validate().is_ok());

        let mut invalid = rule();
        invalid.baseline = 5;
        assert_eq!(
            invalid.validate(),
            Err(RuleProblem::TooSmall { field: "baseline", minimum: 10 })
        );

        let mut invalid = rule();
        invalid.recent = 1;
        assert_eq!(invalid.validate(), Err(RuleProblem::TooSmall { field: "recent", minimum: 2 }));

        let mut invalid = rule();
        invalid.critical_h = 1.0;
        assert_eq!(
            invalid.validate(),
            Err(RuleProblem::Smaller { field: "critical_h", other: "warning_h" })
        );

        let mut invalid = rule();
        invalid.drift = -1.0;
        assert_eq!(invalid.validate(), Err(RuleProblem::NotFinite { field: "drift" }));
    }
}
