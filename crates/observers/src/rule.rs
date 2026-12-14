use std::collections::BTreeMap;

use sysora_event_engine::{Freshness, Observed, Series, Window};
use sysora_telemetry::{SeriesKey, Timestamp};
use thiserror::Error;

use crate::episodes::{Episodes, Transition, Vanished};
use crate::{Domain, Finding, Outcome, Output, Phase, Severity, Subject, Update};

pub const DEFAULT_RAISE_AFTER: u32 = 3;
pub const DEFAULT_CLEAR_AFTER: u32 = 3;

pub const fn default_raise_after() -> u32 {
    DEFAULT_RAISE_AFTER
}

pub const fn default_clear_after() -> u32 {
    DEFAULT_CLEAR_AFTER
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum RuleProblem {
    #[error("the rule id is empty")]
    EmptyId,
    #[error("the metric name is empty")]
    EmptyMetric,
    #[error("neither a warning nor a critical threshold is set")]
    NoThreshold,
    #[error("the warning and critical thresholds are not ordered for this comparison")]
    ThresholdOrder,
    #[error("{field} must be a finite number")]
    NotFinite { field: &'static str },
    #[error("{field} must be greater than zero")]
    NotPositive { field: &'static str },
    #[error("{field} must be at least {minimum}")]
    TooSmall { field: &'static str, minimum: usize },
    #[error("{field} must not be smaller than {other}")]
    Smaller { field: &'static str, other: &'static str },
}

pub trait Rule: Clone {
    fn id(&self) -> &str;

    fn validate(&self) -> Result<(), RuleProblem>;
}

pub(crate) fn check_identity(id: &str, metric: &str) -> Result<(), RuleProblem> {
    if id.trim().is_empty() {
        return Err(RuleProblem::EmptyId);
    }
    if metric.trim().is_empty() {
        return Err(RuleProblem::EmptyMetric);
    }
    Ok(())
}

pub(crate) fn check_hysteresis(raise_after: u32, clear_after: u32) -> Result<(), RuleProblem> {
    if raise_after == 0 {
        return Err(RuleProblem::TooSmall { field: "raise_after", minimum: 1 });
    }
    if clear_after == 0 {
        return Err(RuleProblem::TooSmall { field: "clear_after", minimum: 1 });
    }
    Ok(())
}

pub(crate) fn check_finite(field: &'static str, value: f64) -> Result<(), RuleProblem> {
    if value.is_finite() { Ok(()) } else { Err(RuleProblem::NotFinite { field }) }
}

pub(crate) fn check_positive(field: &'static str, value: f64) -> Result<(), RuleProblem> {
    check_finite(field, value)?;
    if value > 0.0 { Ok(()) } else { Err(RuleProblem::NotPositive { field }) }
}

pub(crate) fn labels_match(required: &BTreeMap<String, String>, key: &SeriesKey) -> bool {
    required.iter().all(|(name, value)| key.labels().get(name) == Some(value.as_str()))
}

#[derive(Clone, Debug)]
pub(crate) struct Reading {
    pub detail: String,
    pub evidence: BTreeMap<String, f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Skip {
    Insufficient,
    Unavailable,
}

impl Skip {
    pub(crate) const fn outcome(self) -> Outcome {
        match self {
            Self::Insufficient => Outcome::Insufficient,
            Self::Unavailable => Outcome::Unavailable,
        }
    }
}

pub(crate) fn observe_window(
    series: &Series,
    count: usize,
    min_points: usize,
    freshness: Freshness,
) -> Result<Window, Skip> {
    match series.observe_last(count, min_points, freshness) {
        Observed::Ready(window) => Ok(window),
        Observed::Insufficient { .. } => Err(Skip::Insufficient),
        Observed::Unavailable(_) => Err(Skip::Unavailable),
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Evaluation {
    pub severity: Option<Severity>,
    pub reading: Option<Reading>,
    pub skip: Option<Skip>,
}

impl Evaluation {
    pub(crate) fn quiet() -> Self {
        Self::default()
    }

    pub(crate) fn skipped(skip: Skip) -> Self {
        Self { skip: Some(skip), ..Self::default() }
    }

    pub(crate) fn new(
        severity: Option<Severity>,
        detail: String,
        evidence: &[(&str, f64)],
    ) -> Self {
        let evidence = evidence.iter().map(|(name, value)| ((*name).to_owned(), *value)).collect();
        Self { severity, reading: Some(Reading { detail, evidence }), skip: None }
    }
}

pub(crate) struct Origin<'a> {
    pub observer: &'a str,
    pub rule: &'a str,
    pub description: &'a str,
    pub domain: Domain,
}

impl Origin<'_> {
    pub(crate) fn finding(
        &self,
        at: Timestamp,
        key: &SeriesKey,
        transition: Transition,
        reading: Option<Reading>,
    ) -> Finding {
        let subject = Subject::of(key);
        let evidence = reading.as_ref().map(|reading| reading.evidence.clone()).unwrap_or_default();
        let summary = match (transition.phase, reading) {
            (Phase::Cleared, _) => format!("{}: {subject} is back within limits", self.description),
            (_, Some(reading)) => format!("{}: {subject} {}", self.description, reading.detail),
            (_, None) => format!("{}: {subject}", self.description),
        };
        self.build(at, transition.phase, transition.severity, subject, summary, evidence)
    }

    pub(crate) fn vanished(&self, at: Timestamp, vanished: &Vanished) -> Finding {
        let subject = Subject::of(&vanished.key);
        let summary = format!("{}: {subject} stopped reporting", self.description);
        self.build(at, Phase::Cleared, vanished.severity, subject, summary, BTreeMap::new())
    }

    fn build(
        &self,
        at: Timestamp,
        phase: Phase,
        severity: Severity,
        subject: Subject,
        summary: String,
        evidence: BTreeMap<String, f64>,
    ) -> Finding {
        Finding {
            at,
            observer: self.observer.to_owned(),
            rule: self.rule.to_owned(),
            domain: self.domain,
            severity,
            phase,
            subject,
            summary,
            evidence,
        }
    }
}

pub(crate) struct Selector<'a> {
    pub metric: &'a str,
    pub labels: &'a BTreeMap<String, String>,
}

pub(crate) fn run_rule(
    episodes: &mut Episodes,
    origin: &Origin<'_>,
    selector: &Selector<'_>,
    update: &Update<'_>,
    output: &mut Output,
    mut evaluate: impl FnMut(&Series) -> Evaluation,
) {
    episodes.begin_round();
    for (key, series) in update.store.by_name(selector.metric) {
        if !labels_match(selector.labels, key) {
            continue;
        }
        let evaluation = evaluate(series);
        if let Some(skip) = evaluation.skip {
            episodes.hold(key);
            output.record(skip.outcome());
            continue;
        }
        output.record(Outcome::Evaluated);
        if let Some(transition) = episodes.observe(key, evaluation.severity) {
            output.finding(origin.finding(update.at, key, transition, evaluation.reading));
        }
    }
    for vanished in episodes.finish_round() {
        output.finding(origin.vanished(update.at, &vanished));
    }
}
