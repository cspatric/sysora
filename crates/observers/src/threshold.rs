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
use crate::statistic::{Computed, default_ewma_window, ewma_of, optional_duration, quantile_of};
use crate::{Domain, Observer, Output, Severity, Update};

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Signal {
    #[default]
    Latest,
    Delta,
    Onset,
    Ewma,
    Quantile,
}

const VALID_SIGNALS: &str = "latest, delta, onset, ewma, quantile";

impl Signal {
    const fn name(self) -> &'static str {
        match self {
            Self::Latest => "latest",
            Self::Delta => "delta",
            Self::Onset => "onset",
            Self::Ewma => "ewma",
            Self::Quantile => "quantile",
        }
    }
}

struct Observation {
    value: f64,
    previous: Option<f64>,
    latest: Option<f64>,
    span: Option<Span>,
}

impl Signal {
    fn read(
        self,
        series: &Series,
        freshness: Freshness,
        active: bool,
    ) -> Result<Observation, Skip> {
        match (self, active) {
            (Self::Delta, _) => {
                let (previous, latest, span) = last_two(series, freshness)?;
                Ok(Observation {
                    value: latest - previous,
                    previous: None,
                    latest: Some(latest),
                    span,
                })
            }
            (Self::Onset, false) => {
                let (previous, latest, span) = last_two(series, freshness)?;
                Ok(Observation { value: latest, previous: Some(previous), latest: None, span })
            }
            (Self::Latest | Self::Onset | Self::Ewma | Self::Quantile, _) => {
                newest(series, freshness)
            }
        }
    }
}

fn newest(series: &Series, freshness: Freshness) -> Result<Observation, Skip> {
    let window = observe_window(series, 1, 1, freshness)?;
    let latest = window.last().ok_or(Skip::Insufficient)?;
    Ok(Observation {
        value: latest.value,
        previous: None,
        latest: None,
        span: Span::observed(series, &window),
    })
}

fn change_of(value: f64) -> String {
    if value > 0.0 {
        format!("rose by {}", number(value))
    } else if value < 0.0 {
        format!("fell by {}", number(-value))
    } else {
        "did not change".to_owned()
    }
}

fn last_two(series: &Series, freshness: Freshness) -> Result<(f64, f64, Option<Span>), Skip> {
    let window = observe_window(series, 2, 2, freshness)?;
    let [previous, latest] = window.points() else {
        return Err(Skip::Insufficient);
    };
    Ok((previous.value, latest.value, Span::observed(series, &window)))
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Comparison {
    Above,
    Below,
}

impl Comparison {
    fn breached(self, value: f64, limit: f64) -> bool {
        match self {
            Self::Above => value > limit,
            Self::Below => value < limit,
        }
    }

    const fn word(self) -> &'static str {
        match self {
            Self::Above => "above",
            Self::Below => "below",
        }
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThresholdRule {
    pub id: String,
    pub description: String,
    pub metric: String,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    pub domain: Domain,
    #[serde(default)]
    pub signal: Signal,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "optional_duration")]
    #[cfg_attr(feature = "schema", schemars(with = "Option<String>"))]
    pub half_life: Option<Duration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quantile: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "optional_duration")]
    #[cfg_attr(feature = "schema", schemars(with = "Option<String>"))]
    pub window: Option<Duration>,
    pub comparison: Comparison,
    #[serde(default)]
    pub warning: Option<f64>,
    #[serde(default)]
    pub critical: Option<f64>,
    #[serde(default = "default_raise_after")]
    pub raise_after: u32,
    #[serde(default = "default_clear_after")]
    pub clear_after: u32,
}

impl ThresholdRule {
    pub fn new(
        id: impl Into<String>,
        description: impl Into<String>,
        metric: impl Into<String>,
        domain: Domain,
        comparison: Comparison,
    ) -> Self {
        Self {
            id: id.into(),
            description: description.into(),
            metric: metric.into(),
            labels: BTreeMap::new(),
            domain,
            signal: Signal::Latest,
            half_life: None,
            quantile: None,
            window: None,
            comparison,
            warning: None,
            critical: None,
            raise_after: default_raise_after(),
            clear_after: default_clear_after(),
        }
    }

    #[must_use]
    pub fn warn(mut self, limit: f64) -> Self {
        self.warning = Some(limit);
        self
    }

    #[must_use]
    pub fn crit(mut self, limit: f64) -> Self {
        self.critical = Some(limit);
        self
    }

    #[must_use]
    pub fn labeled(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.labels.insert(key.into(), value.into());
        self
    }

    #[must_use]
    pub fn on_delta(mut self) -> Self {
        self.signal = Signal::Delta;
        self
    }

    #[must_use]
    pub fn at_onset(mut self) -> Self {
        self.signal = Signal::Onset;
        self
    }

    #[must_use]
    pub fn on_ewma(mut self, half_life: Duration, window: Option<Duration>) -> Self {
        self.signal = Signal::Ewma;
        self.half_life = Some(half_life);
        self.window = window;
        self
    }

    #[must_use]
    pub fn on_quantile(mut self, quantile: f64, window: Duration) -> Self {
        self.signal = Signal::Quantile;
        self.quantile = Some(quantile);
        self.window = Some(window);
        self
    }

    #[must_use]
    pub fn sustain(mut self, raise_after: u32, clear_after: u32) -> Self {
        self.raise_after = raise_after;
        self.clear_after = clear_after;
        self
    }

    fn severity_for(&self, value: f64) -> Option<Severity> {
        if self.critical.is_some_and(|limit| self.comparison.breached(value, limit)) {
            return Some(Severity::Critical);
        }
        if self.warning.is_some_and(|limit| self.comparison.breached(value, limit)) {
            return Some(Severity::Warning);
        }
        None
    }

    fn limit_for(&self, severity: Severity) -> Option<f64> {
        match severity {
            Severity::Critical => self.critical.or(self.warning),
            _ => self.warning.or(self.critical),
        }
    }

    fn evaluate_statistic(&self, series: &Series, freshness: Freshness) -> Evaluation {
        let (computed, wording, parameters) = if self.signal == Signal::Ewma {
            let (Some(half_life), window) = (self.half_life, self.window) else {
                return Evaluation::skipped(Skip::Unavailable);
            };
            let window = window.unwrap_or_else(|| default_ewma_window(half_life));
            let computed = ewma_of(series, freshness, half_life, window);
            let wording = format!(
                "over {} (half-life {})",
                duration(window.as_secs_f64()),
                duration(half_life.as_secs_f64())
            );
            (
                computed,
                ("a moving average of", wording),
                vec![("half_life_seconds", half_life.as_secs_f64())],
            )
        } else {
            let (Some(quantile), Some(window)) = (self.quantile, self.window) else {
                return Evaluation::skipped(Skip::Unavailable);
            };
            let computed = quantile_of(series, freshness, quantile, window);
            let wording =
                format!("over {} (quantile {})", duration(window.as_secs_f64()), number(quantile));
            (computed, ("a quantile of", wording), vec![("quantile", quantile)])
        };
        let Computed { value, latest, window, window_seconds } = match computed {
            Ok(computed) => computed,
            Err(skip) => return Evaluation::skipped(skip),
        };
        let severity = self.severity_for(value);
        let reading = format!("has {} {} {}", wording.0, number(value), wording.1);
        let detail = match severity.and_then(|severity| self.limit_for(severity)) {
            Some(limit) => format!("{reading} ({} {})", self.comparison.word(), number(limit)),
            None => reading,
        };
        let mut evidence = vec![("value", value), ("latest", latest)];
        if let Some(limit) = severity.and_then(|severity| self.limit_for(severity)) {
            evidence.push(("threshold", limit));
        }
        evidence.extend(parameters);
        evidence.push(("window_seconds", window_seconds));
        #[allow(clippy::cast_precision_loss)]
        evidence.push(("points", window.len() as f64));
        let span = Span::observed(series, &window);
        Evaluation::new(severity, detail, &evidence).within(span)
    }

    fn evaluate(&self, series: &Series, freshness: Freshness, active: bool) -> Evaluation {
        if matches!(self.signal, Signal::Ewma | Signal::Quantile) {
            return self.evaluate_statistic(series, freshness);
        }
        let observation = match self.signal.read(series, freshness, active) {
            Ok(observation) => observation,
            Err(skip) => return Evaluation::skipped(skip),
        };
        let value = observation.value;
        let severity = self.severity_for(value).filter(|severity| {
            observation
                .previous
                .is_none_or(|previous| Some(*severity) > self.severity_for(previous))
        });
        let limit = severity.and_then(|severity| self.limit_for(severity));
        let mut evidence = vec![("value", value)];
        let reading = match observation.latest {
            Some(_) => change_of(value),
            None => format!("is {}", number(value)),
        };
        let detail = match limit {
            Some(limit) => {
                evidence.push(("threshold", limit));
                format!("{reading} ({} {})", self.comparison.word(), number(limit))
            }
            None => reading,
        };
        if let Some(previous) = observation.previous {
            evidence.push(("previous", previous));
        }
        if let Some(latest) = observation.latest {
            evidence.push(("latest", latest));
        }
        Evaluation::new(severity, detail, &evidence).within(observation.span)
    }
}

impl ThresholdRule {
    fn check_statistic(&self) -> Result<(), RuleProblem> {
        let signal = self.signal;
        let keys = [
            ("half_life", self.half_life.is_some(), Signal::Ewma),
            ("quantile", self.quantile.is_some(), Signal::Quantile),
        ];
        for (key, present, owner) in keys {
            if present && signal != owner {
                return Err(RuleProblem::ForeignKey {
                    key,
                    signal: signal.name(),
                    belongs_to: owner.name(),
                    valid: VALID_SIGNALS,
                });
            }
            if !present && signal == owner {
                return Err(RuleProblem::MissingKey { key, signal: signal.name() });
            }
        }
        if self.window.is_some() && !matches!(signal, Signal::Ewma | Signal::Quantile) {
            return Err(RuleProblem::ForeignKey {
                key: "window",
                signal: signal.name(),
                belongs_to: "ewma or quantile",
                valid: VALID_SIGNALS,
            });
        }
        if signal == Signal::Quantile && self.window.is_none() {
            return Err(RuleProblem::MissingKey { key: "window", signal: signal.name() });
        }
        if let Some(quantile) = self.quantile
            && !(quantile > 0.0 && quantile < 1.0)
        {
            return Err(RuleProblem::Quantile);
        }
        if let Some(window) = self.window
            && window.is_zero()
        {
            return Err(RuleProblem::NotPositive { field: "window" });
        }
        if let Some(half_life) = self.half_life {
            sysora_event_engine::Ewma::new(half_life).map_err(|_| RuleProblem::HalfLife)?;
            if self.window.is_some_and(|window| window < half_life) {
                return Err(RuleProblem::Smaller { field: "window", other: "half_life" });
            }
        }
        Ok(())
    }
}

impl Rule for ThresholdRule {
    fn id(&self) -> &str {
        &self.id
    }

    fn validate(&self) -> Result<(), RuleProblem> {
        check_identity(&self.id, &self.metric)?;
        check_hysteresis(self.raise_after, self.clear_after)?;
        self.check_statistic()?;
        if self.signal == Signal::Onset && self.raise_after != 1 {
            return Err(RuleProblem::OnsetRaiseAfter);
        }
        match (self.warning, self.critical) {
            (None, None) => Err(RuleProblem::NoThreshold),
            (Some(warning), Some(critical)) => {
                check_finite("warning", warning)?;
                check_finite("critical", critical)?;
                let ordered = match self.comparison {
                    Comparison::Above => warning <= critical,
                    Comparison::Below => warning >= critical,
                };
                if ordered { Ok(()) } else { Err(RuleProblem::ThresholdOrder) }
            }
            (Some(limit), None) => check_finite("warning", limit),
            (None, Some(limit)) => check_finite("critical", limit),
        }
    }
}

#[derive(Debug)]
struct State {
    rule: ThresholdRule,
    episodes: Episodes,
}

#[derive(Debug)]
pub struct ThresholdObserver {
    states: Vec<State>,
}

impl ThresholdObserver {
    pub fn new(rules: Vec<ThresholdRule>) -> Self {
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

impl Observer for ThresholdObserver {
    fn name(&self) -> &'static str {
        "threshold"
    }

    fn observe(&mut self, update: &Update<'_>, output: &mut Output) {
        for state in &mut self.states {
            let rule = &state.rule;
            let origin = Origin {
                observer: "threshold",
                rule: &rule.id,
                description: &rule.description,
                domain: rule.domain,
            };
            let selector = Selector { metric: &rule.metric, labels: &rule.labels };
            run_rule(&mut state.episodes, &origin, &selector, update, output, |series, active| {
                rule.evaluate(series, update.freshness(), active)
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use sysora_event_engine::GapReason;
    use sysora_telemetry::SeriesKey;

    use super::{Comparison, Signal, ThresholdObserver, ThresholdRule};
    use crate::rule::{Rule, RuleProblem};
    use crate::testing::{Harness, STEP_MILLIS};
    use crate::{Domain, Phase, Severity};

    fn memory_rule() -> ThresholdRule {
        ThresholdRule::new(
            "memory.high_usage",
            "Memory usage is high",
            "mem.used_percent",
            Domain::Memory,
            Comparison::Above,
        )
        .warn(90.0)
        .crit(97.0)
        .sustain(2, 2)
    }

    fn observer(rule: ThresholdRule) -> ThresholdObserver {
        ThresholdObserver::new(vec![rule])
    }

    #[test]
    fn stays_silent_while_the_value_is_within_limits() {
        let mut harness = Harness::new();
        let mut observer = observer(memory_rule());
        let findings = harness.series(&mut observer, "mem.used_percent", &[50.0, 60.0, 89.0, 90.0]);
        assert_eq!(findings, Vec::new());
    }

    #[test]
    fn raises_after_the_sustain_count_and_names_the_limit() {
        let mut harness = Harness::new();
        let mut observer = observer(memory_rule());
        let findings = harness.series(&mut observer, "mem.used_percent", &[91.0, 92.0]);
        assert_eq!(findings.len(), 1);
        let finding = &findings[0];
        assert_eq!(finding.phase, Phase::Raised);
        assert_eq!(finding.severity, Severity::Warning);
        assert_eq!(finding.observer, "threshold");
        assert_eq!(finding.rule, "memory.high_usage");
        assert_eq!(finding.summary, "Memory usage is high: mem.used_percent is 92 (above 90)");
        assert!((finding.evidence["value"] - 92.0).abs() < 1e-9);
        assert!((finding.evidence["threshold"] - 90.0).abs() < 1e-9);
    }

    #[test]
    fn escalates_to_critical_and_clears_when_the_value_recovers() {
        let mut harness = Harness::new();
        let mut observer = observer(memory_rule());
        let findings =
            harness.series(&mut observer, "mem.used_percent", &[91.0, 91.0, 98.0, 40.0, 40.0]);
        let phases: Vec<(Phase, Severity)> =
            findings.iter().map(|finding| (finding.phase, finding.severity)).collect();
        assert_eq!(
            phases,
            [
                (Phase::Raised, Severity::Warning),
                (Phase::Updated, Severity::Critical),
                (Phase::Cleared, Severity::Critical),
            ]
        );
        assert!(findings[2].summary.ends_with("is back within limits"));
    }

    #[test]
    fn below_comparisons_fire_when_the_value_drops() {
        let rule = ThresholdRule::new(
            "storage.low_space",
            "Free space is low",
            "fs.avail_bytes",
            Domain::Storage,
            Comparison::Below,
        )
        .crit(1_000.0)
        .sustain(1, 1);
        let mut harness = Harness::new();
        let mut observer = observer(rule);
        let findings = harness.series(&mut observer, "fs.avail_bytes", &[5_000.0, 900.0]);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].severity, Severity::Critical);
        assert!(findings[0].summary.contains("below 1000"));
    }

    #[test]
    fn label_filters_select_only_matching_series() {
        let rule = ThresholdRule::new(
            "memory.pressure",
            "Memory pressure",
            "pressure.some_avg10",
            Domain::Memory,
            Comparison::Above,
        )
        .labeled("resource", "memory")
        .warn(10.0)
        .sustain(1, 1);
        let mut harness = Harness::new();
        harness.feed("pressure.some_avg10", &[("resource", "cpu")], 90.0);
        harness.feed("pressure.some_avg10", &[("resource", "memory")], 50.0);
        let mut observer = observer(rule);
        let output = harness.observe(&mut observer);
        assert_eq!(output.findings().len(), 1);
        assert_eq!(output.findings()[0].subject.labels["resource"], "memory");
    }

    #[test]
    fn every_matching_series_has_its_own_episode() {
        let rule = ThresholdRule::new(
            "storage.fs_full",
            "Filesystem is nearly full",
            "fs.used_percent",
            Domain::Storage,
            Comparison::Above,
        )
        .warn(85.0)
        .sustain(1, 1);
        let mut harness = Harness::new();
        harness.feed("fs.used_percent", &[("mount", "/")], 95.0);
        harness.feed("fs.used_percent", &[("mount", "/data")], 10.0);
        let mut observer = observer(rule);
        let output = harness.observe(&mut observer);
        assert_eq!(output.findings().len(), 1);
        assert_eq!(output.findings()[0].subject.labels["mount"], "/");
    }

    #[test]
    fn delta_rules_fire_on_increases_and_stop_when_the_counter_is_flat() {
        let rule = ThresholdRule::new(
            "memory.oom_kill",
            "The kernel killed a process",
            "vm.oom_kills_total",
            Domain::Memory,
            Comparison::Above,
        )
        .crit(0.0)
        .on_delta()
        .sustain(1, 2);
        let mut harness = Harness::new();
        let mut observer = observer(rule);
        let findings =
            harness.series(&mut observer, "vm.oom_kills_total", &[3.0, 3.0, 4.0, 4.0, 4.0]);
        let phases: Vec<Phase> = findings.iter().map(|finding| finding.phase).collect();
        assert_eq!(phases, [Phase::Raised, Phase::Cleared]);
        assert!((findings[0].evidence["value"] - 1.0).abs() < 1e-9);
    }

    #[test]
    fn a_delta_finding_names_the_change_and_keeps_the_counter_as_evidence() {
        let rule = ThresholdRule::new(
            "memory.oom_kill",
            "The kernel killed a process",
            "vm.oom_kills_total",
            Domain::Memory,
            Comparison::Above,
        )
        .crit(0.0)
        .on_delta()
        .sustain(1, 2);
        let mut harness = Harness::new();
        let mut observer = observer(rule);
        let findings = harness.series(
            &mut observer,
            "vm.oom_kills_total",
            &[310.0, 310.0, 311.0, 311.0, 311.0],
        );
        assert_eq!(
            findings[0].summary,
            "The kernel killed a process: vm.oom_kills_total rose by 1 (above 0)"
        );
        assert!((findings[0].evidence["value"] - 1.0).abs() < 1e-9);
        assert!((findings[0].evidence["latest"] - 311.0).abs() < 1e-9);
        assert!((findings[0].evidence["threshold"] - 0.0).abs() < 1e-9);
        assert_eq!(
            findings[1].summary,
            "The kernel killed a process: vm.oom_kills_total is back within limits"
        );
        assert!((findings[1].evidence["latest"] - 311.0).abs() < 1e-9);
    }

    #[test]
    fn a_delta_that_falls_is_worded_as_a_fall() {
        let rule = ThresholdRule::new(
            "storage.shrinking",
            "Free space is shrinking",
            "fs.avail_bytes",
            Domain::Storage,
            Comparison::Below,
        )
        .crit(-1_000.0)
        .on_delta()
        .sustain(1, 1);
        let mut harness = Harness::new();
        let mut observer = observer(rule);
        let findings =
            harness.series(&mut observer, "fs.avail_bytes", &[9_000.0, 9_000.0, 5_000.0]);
        assert_eq!(findings.len(), 1);
        assert_eq!(
            findings[0].summary,
            "Free space is shrinking: fs.avail_bytes fell by 4000 (below -1000)"
        );
    }

    #[test]
    fn a_latest_rule_still_reads_as_a_value_and_has_no_latest_evidence() {
        let mut harness = Harness::new();
        let mut observer = observer(memory_rule());
        let findings = harness.series(&mut observer, "mem.used_percent", &[91.0, 92.0]);
        assert_eq!(findings[0].summary, "Memory usage is high: mem.used_percent is 92 (above 90)");
        assert!(!findings[0].evidence.contains_key("latest"));
    }

    #[test]
    fn a_series_that_disappears_clears_its_finding() {
        let mut harness = Harness::new();
        let mut observer = observer(memory_rule().sustain(1, 5));
        harness.series(&mut observer, "mem.used_percent", &[95.0]);
        harness.store.evict_stale(
            sysora_telemetry::Timestamp::from_unix_millis(u64::MAX / 2),
            std::time::Duration::from_secs(1),
        );
        let output = harness.observe(&mut observer);
        assert_eq!(output.findings().len(), 1);
        assert_eq!(output.findings()[0].phase, Phase::Cleared);
        assert!(output.findings()[0].summary.ends_with("stopped reporting"));
    }

    #[test]
    fn stale_data_holds_an_open_finding_instead_of_clearing_it() {
        let mut harness = Harness::new();
        let mut observer = observer(memory_rule());
        harness.series(&mut observer, "mem.used_percent", &[95.0, 95.0]);
        let mut unavailable = 0;
        for _ in 0..6 {
            let output = harness.observe(&mut observer);
            harness.tick();
            assert_eq!(output.findings().len(), 0);
            unavailable += output.outcomes().unavailable;
        }
        assert_eq!(unavailable, 6);
        let findings = harness.series(&mut observer, "mem.used_percent", &[40.0, 40.0]);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].phase, Phase::Cleared);
    }

    #[test]
    fn stale_data_does_not_raise_a_finding() {
        let mut harness = Harness::new();
        let mut observer = observer(memory_rule());
        harness.feed("mem.used_percent", &[], 99.0);
        for _ in 0..6 {
            harness.tick();
            assert_eq!(harness.observe(&mut observer).findings().len(), 0);
        }
    }

    #[test]
    fn a_delta_waits_for_two_points_after_an_interruption() {
        let rule = ThresholdRule::new(
            "memory.oom_kill",
            "The kernel killed a process",
            "vm.oom_kills_total",
            Domain::Memory,
            Comparison::Above,
        )
        .crit(0.0)
        .on_delta()
        .sustain(1, 2);
        let mut harness = Harness::new();
        let mut observer = observer(rule);
        harness.series(&mut observer, "vm.oom_kills_total", &[3.0, 3.0]);
        harness.store.interrupt(
            &SeriesKey::bare("vm.oom_kills_total"),
            harness.at,
            GapReason::CounterReset,
        );
        let output = harness.round(&mut observer, &[("vm.oom_kills_total", 9.0)]);
        assert_eq!(output.findings().len(), 0);
        assert_eq!(output.outcomes().insufficient, 1);
        let output = harness.round(&mut observer, &[("vm.oom_kills_total", 12.0)]);
        assert_eq!(output.findings().len(), 1);
        assert_eq!(output.outcomes().evaluated, 1);
    }

    #[test]
    fn a_relaxed_freshness_accepts_a_point_from_the_previous_round() {
        let mut harness = Harness::new();
        let mut observer = observer(memory_rule());
        harness.feed("mem.used_percent", &[], 95.0);
        harness.tick();
        let update = crate::Update::new(harness.at, &[], &harness.store)
            .max_age(std::time::Duration::from_secs(15));
        let mut output = crate::Output::new();
        crate::Observer::observe(&mut observer, &update, &mut output);
        assert_eq!(output.outcomes().evaluated, 1);
        assert_eq!(output.outcomes().unavailable, 0);
    }

    #[test]
    fn validation_catches_misconfigured_rules() {
        let valid = memory_rule();
        assert!(valid.validate().is_ok());

        let mut rule = valid.clone();
        rule.warning = None;
        rule.critical = None;
        assert_eq!(rule.validate(), Err(RuleProblem::NoThreshold));

        let mut rule = valid.clone();
        rule.warning = Some(99.0);
        assert_eq!(rule.validate(), Err(RuleProblem::ThresholdOrder));

        let mut rule = valid.clone();
        rule.comparison = Comparison::Below;
        assert_eq!(rule.validate(), Err(RuleProblem::ThresholdOrder));

        let mut rule = valid.clone();
        rule.critical = Some(f64::NAN);
        assert_eq!(rule.validate(), Err(RuleProblem::NotFinite { field: "critical" }));

        let mut rule = valid.clone();
        rule.metric = " ".to_owned();
        assert_eq!(rule.validate(), Err(RuleProblem::EmptyMetric));

        let mut rule = valid;
        rule.raise_after = 0;
        assert_eq!(
            rule.validate(),
            Err(RuleProblem::TooSmall { field: "raise_after", minimum: 1 })
        );
    }

    #[test]
    fn rules_parse_from_toml_with_defaults() {
        let rule: ThresholdRule = toml::from_str(
            r#"
id = "custom.disk"
description = "Disk is busy"
metric = "disk.busy_percent"
domain = "storage"
comparison = "above"
warning = 90.0
"#,
        )
        .unwrap();
        assert_eq!(rule.raise_after, 3);
        assert_eq!(rule.clear_after, 3);
        assert!(rule.labels.is_empty());
        assert!(rule.validate().is_ok());
    }

    #[test]
    fn unknown_rule_keys_are_rejected() {
        let result: Result<ThresholdRule, _> = toml::from_str(
            r#"
id = "x"
description = "x"
metric = "x"
domain = "memory"
comparison = "above"
warn = 1.0
"#,
        );
        assert!(result.is_err());
    }

    #[test]
    fn a_raised_finding_names_the_latest_point_as_its_window() {
        let mut harness = Harness::new();
        let mut observer = observer(memory_rule().sustain(1, 1));
        let findings = harness.series(&mut observer, "mem.used_percent", &[95.0]);
        let finding = &findings[0];
        assert_eq!(finding.windows.len(), 1);
        let window = &finding.windows[0];
        assert_eq!(window.subject.metric, "mem.used_percent");
        assert_eq!(window.points, 1);
        assert_eq!(window.from, finding.at);
        assert_eq!(window.to, finding.at);
        assert_eq!(window.bounded_by, None);
    }

    #[test]
    fn a_delta_rule_names_the_two_points_it_compared() {
        let rule = ThresholdRule::new(
            "memory.oom_kill",
            "The kernel killed a process",
            "vm.oom_kills_total",
            Domain::Memory,
            Comparison::Above,
        )
        .crit(0.0)
        .on_delta()
        .sustain(1, 1);
        let mut harness = Harness::new();
        let mut observer = observer(rule);
        let findings =
            harness.series(&mut observer, "vm.oom_kills_total", &[3.0, 3.0, 4.0, 4.0, 4.0]);
        let phases: Vec<Phase> = findings.iter().map(|finding| finding.phase).collect();
        assert_eq!(phases, [Phase::Raised, Phase::Cleared]);
        for finding in &findings {
            assert_eq!(finding.windows.len(), 1);
            let window = &finding.windows[0];
            assert_eq!(window.points, 2);
            assert_eq!(window.to, finding.at);
            assert_eq!(window.from.as_unix_millis(), finding.at.as_unix_millis() - STEP_MILLIS);
        }
    }

    #[test]
    fn a_window_carries_the_labels_of_its_series() {
        let rule = ThresholdRule::new(
            "storage.fs_full",
            "Filesystem is nearly full",
            "fs.used_percent",
            Domain::Storage,
            Comparison::Above,
        )
        .warn(85.0)
        .sustain(1, 1);
        let mut harness = Harness::new();
        harness.feed("fs.used_percent", &[("mount", "/data")], 95.0);
        let mut observer = observer(rule);
        let output = harness.observe(&mut observer);
        assert_eq!(output.findings()[0].windows[0].subject.labels["mount"], "/data");
    }

    #[test]
    fn a_series_that_stopped_reporting_has_no_window_to_show() {
        let mut harness = Harness::new();
        let mut observer = observer(memory_rule().sustain(1, 5));
        harness.series(&mut observer, "mem.used_percent", &[95.0]);
        harness.store.evict_stale(
            sysora_telemetry::Timestamp::from_unix_millis(u64::MAX / 2),
            std::time::Duration::from_secs(1),
        );
        let output = harness.observe(&mut observer);
        assert_eq!(output.findings().len(), 1);
        assert_eq!(output.findings()[0].windows, Vec::new());
    }

    fn read_only_rule() -> ThresholdRule {
        ThresholdRule::new(
            "storage.read_only",
            "A filesystem turned read-only",
            "fs.read_only",
            Domain::Storage,
            Comparison::Above,
        )
        .warn(0.0)
        .at_onset()
        .sustain(1, 2)
    }

    fn banded_onset_rule() -> ThresholdRule {
        memory_rule().at_onset().sustain(1, 2)
    }

    #[test]
    fn an_onset_rule_raises_when_a_reading_crosses_the_limit() {
        let mut harness = Harness::new();
        let mut observer = observer(read_only_rule());
        let findings = harness.series(&mut observer, "fs.read_only", &[0.0, 0.0, 1.0]);
        assert_eq!(findings.len(), 1);
        let finding = &findings[0];
        assert_eq!(finding.phase, Phase::Raised);
        assert_eq!(finding.severity, Severity::Warning);
        assert_eq!(finding.summary, "A filesystem turned read-only: fs.read_only is 1 (above 0)");
        assert!((finding.evidence["value"] - 1.0).abs() < 1e-9);
        assert!(finding.evidence["previous"].abs() < 1e-9);
        assert!(finding.evidence["threshold"].abs() < 1e-9);
    }

    #[test]
    fn an_onset_rule_names_the_two_readings_around_the_crossing() {
        let mut harness = Harness::new();
        let mut observer = observer(read_only_rule());
        let findings = harness.series(&mut observer, "fs.read_only", &[0.0, 1.0]);
        let finding = &findings[0];
        assert_eq!(finding.windows.len(), 1);
        let window = &finding.windows[0];
        assert_eq!(window.points, 2);
        assert_eq!(window.to, finding.at);
        assert_eq!(window.from.as_unix_millis(), finding.at.as_unix_millis() - STEP_MILLIS);
    }

    #[test]
    fn an_onset_rule_ignores_a_series_that_starts_beyond_the_limit() {
        let mut harness = Harness::new();
        let mut observer = observer(read_only_rule());
        let findings = harness.series(&mut observer, "fs.read_only", &[1.0, 1.0, 1.0, 1.0]);
        assert_eq!(findings, Vec::new());
    }

    #[test]
    fn an_onset_rule_waits_for_a_second_reading_before_it_can_tell_a_crossing() {
        let mut harness = Harness::new();
        let mut observer = observer(read_only_rule());
        let output = harness.round(&mut observer, &[("fs.read_only", 1.0)]);
        assert_eq!(output.findings().len(), 0);
        assert_eq!(output.outcomes().insufficient, 1);
        assert_eq!(output.outcomes().evaluated, 0);
    }

    #[test]
    fn an_onset_finding_lasts_until_the_reading_recovers() {
        let mut harness = Harness::new();
        let mut observer = observer(read_only_rule());
        let findings = harness.series(
            &mut observer,
            "fs.read_only",
            &[0.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0],
        );
        let phases: Vec<Phase> = findings.iter().map(|finding| finding.phase).collect();
        assert_eq!(phases, [Phase::Raised, Phase::Cleared]);
        assert!(findings[1].summary.ends_with("is back within limits"));
    }

    #[test]
    fn an_onset_rule_raises_again_when_the_reading_crosses_the_limit_a_second_time() {
        let mut harness = Harness::new();
        let mut observer = observer(read_only_rule());
        let findings =
            harness.series(&mut observer, "fs.read_only", &[0.0, 1.0, 0.0, 0.0, 1.0, 1.0]);
        let phases: Vec<Phase> = findings.iter().map(|finding| finding.phase).collect();
        assert_eq!(phases, [Phase::Raised, Phase::Cleared, Phase::Raised]);
    }

    #[test]
    fn an_onset_rule_does_not_raise_for_a_series_that_reappears_beyond_the_limit() {
        let mut harness = Harness::new();
        let mut observer = observer(read_only_rule());
        harness.series(&mut observer, "fs.read_only", &[0.0, 0.0]);
        harness.store.interrupt(&SeriesKey::bare("fs.read_only"), harness.at, GapReason::ClockStep);
        let findings = harness.series(&mut observer, "fs.read_only", &[1.0, 1.0, 1.0]);
        assert_eq!(findings, Vec::new());
    }

    #[test]
    fn an_onset_rule_judges_every_series_on_its_own() {
        let mut harness = Harness::new();
        let mut observer = observer(read_only_rule());
        let mut findings = Vec::new();
        for data in [0.0, 0.0, 1.0, 1.0] {
            harness.feed("fs.read_only", &[("mount", "/")], 1.0);
            harness.feed("fs.read_only", &[("mount", "/data")], data);
            findings.extend(harness.observe(&mut observer).into_parts().0);
            harness.tick();
        }
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].subject.labels["mount"], "/data");
    }

    #[test]
    fn an_onset_rule_escalates_while_the_finding_is_held() {
        let mut harness = Harness::new();
        let mut observer = observer(banded_onset_rule());
        let findings = harness.series(
            &mut observer,
            "mem.used_percent",
            &[50.0, 91.0, 98.0, 98.0, 40.0, 40.0],
        );
        let phases: Vec<(Phase, Severity)> =
            findings.iter().map(|finding| (finding.phase, finding.severity)).collect();
        assert_eq!(
            phases,
            [
                (Phase::Raised, Severity::Warning),
                (Phase::Updated, Severity::Critical),
                (Phase::Cleared, Severity::Critical),
            ]
        );
    }

    #[test]
    fn an_onset_rule_counts_a_jump_to_a_worse_band_as_a_crossing() {
        let mut harness = Harness::new();
        let mut observer = observer(banded_onset_rule());
        let findings = harness.series(&mut observer, "mem.used_percent", &[91.0, 92.0, 99.0]);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].phase, Phase::Raised);
        assert_eq!(findings[0].severity, Severity::Critical);
    }

    #[test]
    fn an_onset_rule_stays_silent_while_the_band_does_not_get_worse() {
        let mut harness = Harness::new();
        let mut observer = observer(banded_onset_rule());
        let findings =
            harness.series(&mut observer, "mem.used_percent", &[91.0, 95.0, 92.0, 99.0, 98.0]);
        let severities: Vec<Severity> = findings.iter().map(|finding| finding.severity).collect();
        assert_eq!(severities, [Severity::Critical]);
    }

    #[test]
    fn an_onset_rule_must_raise_on_the_round_of_the_crossing() {
        let mut rule = read_only_rule();
        rule.raise_after = 2;
        assert_eq!(rule.validate(), Err(RuleProblem::OnsetRaiseAfter));
        rule.raise_after = 1;
        assert!(rule.validate().is_ok());
    }

    #[test]
    fn the_onset_signal_parses_from_toml() {
        let rule: ThresholdRule = toml::from_str(
            r#"
id = "custom.read_only"
description = "A filesystem turned read-only"
metric = "fs.read_only"
domain = "storage"
comparison = "above"
warning = 0.0
signal = "onset"
raise_after = 1
"#,
        )
        .unwrap();
        assert_eq!(rule.signal, Signal::Onset);
        assert!(rule.validate().is_ok());
    }
}
