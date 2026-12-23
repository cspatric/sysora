use std::collections::BTreeMap;

use sysora_event_engine::{Freshness, Interruption, Observed, Series, Window};
use sysora_telemetry::{SeriesKey, Timestamp};
use thiserror::Error;

use crate::episodes::{Episodes, Transition, Vanished};
use crate::history::History;
use crate::{Domain, EvidenceWindow, Finding, Outcome, Output, Phase, Severity, Subject, Update};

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
    #[error("{field} must be at most {maximum}")]
    TooLarge { field: &'static str, maximum: &'static str },
    #[error("signal = \"{signal}\" needs the key `{key}`")]
    MissingKey { key: &'static str, signal: &'static str },
    #[error(
        "the key `{key}` does not apply to signal = \"{signal}\", it belongs to signal = {belongs_to}; the valid signals are {valid}"
    )]
    ForeignKey {
        key: &'static str,
        signal: &'static str,
        belongs_to: &'static str,
        valid: &'static str,
    },
    #[error("quantile must be above 0 and below 1")]
    Quantile,
    #[error("half_life must be at least 1ms and at most one year")]
    HalfLife,
    #[error("an onset rule raises on the round of the crossing, so raise_after must be 1")]
    OnsetRaiseAfter,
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
pub(crate) struct Span {
    from: Timestamp,
    to: Timestamp,
    points: u32,
    bounded_by: Option<Interruption>,
}

impl Span {
    pub(crate) fn observed(series: &Series, window: &Window) -> Option<Self> {
        let first = window.first()?;
        let last = window.last()?;
        let segment = series.segment_len();
        let cut = window.len() == segment && segment < series.len();
        Some(Self {
            from: first.at,
            to: last.at,
            points: u32::try_from(window.len()).unwrap_or(u32::MAX),
            bounded_by: series.last_interruption().filter(|_| cut),
        })
    }

    pub(crate) fn of_history(history: &History) -> Option<Self> {
        let first = history.points.first()?;
        let last = history.points.last()?;
        Some(Self {
            from: first.at,
            to: last.at,
            points: u32::try_from(history.points.len()).unwrap_or(u32::MAX),
            bounded_by: history.cut,
        })
    }

    pub(crate) fn describe(self, subject: Subject) -> EvidenceWindow {
        EvidenceWindow {
            subject,
            from: self.from,
            to: self.to,
            points: self.points,
            bounded_by: self.bounded_by,
        }
    }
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
    pub span: Option<Span>,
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
        Self { severity, reading: Some(Reading { detail, evidence }), skip: None, span: None }
    }

    #[must_use]
    pub(crate) fn within(mut self, span: Option<Span>) -> Self {
        self.span = span;
        self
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
        windows: Vec<EvidenceWindow>,
    ) -> Finding {
        let subject = Subject::of(key);
        let evidence = reading.as_ref().map(|reading| reading.evidence.clone()).unwrap_or_default();
        let summary = match (transition.phase, reading) {
            (Phase::Cleared, _) => format!("{}: {subject} is back within limits", self.description),
            (_, Some(reading)) => format!("{}: {subject} {}", self.description, reading.detail),
            (_, None) => format!("{}: {subject}", self.description),
        };
        let mut finding =
            self.build(at, transition.phase, transition.severity, subject, summary, evidence);
        finding.windows = windows;
        finding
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
            windows: Vec::new(),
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
    mut evaluate: impl FnMut(&Series, bool) -> Evaluation,
) {
    run_keyed_rule(episodes, origin, selector, update, output, |_, series, active| {
        evaluate(series, active)
    });
}

pub(crate) fn run_keyed_rule(
    episodes: &mut Episodes,
    origin: &Origin<'_>,
    selector: &Selector<'_>,
    update: &Update<'_>,
    output: &mut Output,
    mut evaluate: impl FnMut(&SeriesKey, &Series, bool) -> Evaluation,
) {
    episodes.begin_round();
    for (key, series) in update.store.by_name(selector.metric) {
        if !labels_match(selector.labels, key) {
            continue;
        }
        let evaluation = evaluate(key, series, episodes.is_active(key));
        if let Some(skip) = evaluation.skip {
            episodes.hold(key);
            output.record(skip.outcome());
            continue;
        }
        output.record(Outcome::Evaluated);
        if let Some(transition) = episodes.observe(key, evaluation.severity) {
            let windows =
                evaluation.span.map(|span| span.describe(Subject::of(key))).into_iter().collect();
            output.finding(origin.finding(update.at, key, transition, evaluation.reading, windows));
        }
    }
    for vanished in episodes.finish_round() {
        output.finding(origin.vanished(update.at, &vanished));
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;
    use std::time::Duration;

    use sysora_event_engine::{Freshness, Interruption, Point, Series, Window};
    use sysora_telemetry::{GapReason, Labels, SeriesKey, Timestamp};

    use super::{Span, observe_window};
    use crate::Subject;

    fn series(capacity: usize) -> Series {
        Series::new(NonZeroUsize::new(capacity).unwrap())
    }

    fn push(series: &mut Series, seconds: u64, value: f64) {
        series.push(Point { at: Timestamp::from_unix_millis(seconds * 1_000), value });
    }

    fn span(series: &Series, count: usize) -> Span {
        let now = series.latest().unwrap().at;
        let freshness = Freshness::new(now, Duration::from_secs(30));
        let window = observe_window(series, count, 1, freshness).unwrap();
        Span::observed(series, &window).unwrap()
    }

    #[test]
    fn a_span_reports_the_first_and_last_point_and_the_length() {
        let mut series = series(16);
        for second in 1..=5 {
            push(&mut series, second, 1.0);
        }
        let span = span(&series, 3);
        assert_eq!(span.from, Timestamp::from_unix_millis(3_000));
        assert_eq!(span.to, Timestamp::from_unix_millis(5_000));
        assert_eq!(span.points, 3);
        assert_eq!(span.bounded_by, None);
    }

    #[test]
    fn a_series_that_was_never_interrupted_is_never_bounded() {
        let mut series = series(16);
        for second in 1..=5 {
            push(&mut series, second, 1.0);
        }
        assert_eq!(span(&series, 100).bounded_by, None);
    }

    #[test]
    fn a_window_that_covers_the_whole_segment_names_the_interruption_that_cut_it() {
        let mut series = series(16);
        for second in 1..=4 {
            push(&mut series, second, 1.0);
        }
        series.interrupt(Timestamp::from_unix_millis(4_500), GapReason::CounterReset);
        for second in 5..=7 {
            push(&mut series, second, 1.0);
        }
        let span = span(&series, 100);
        assert_eq!(span.points, 3);
        assert_eq!(span.from, Timestamp::from_unix_millis(5_000));
        assert_eq!(
            span.bounded_by,
            Some(Interruption {
                at: Timestamp::from_unix_millis(4_500),
                reason: GapReason::CounterReset,
            })
        );
    }

    #[test]
    fn a_window_shorter_than_the_segment_is_not_bounded_by_the_interruption() {
        let mut series = series(16);
        for second in 1..=4 {
            push(&mut series, second, 1.0);
        }
        series.interrupt(Timestamp::from_unix_millis(4_500), GapReason::ClockStep);
        for second in 5..=7 {
            push(&mut series, second, 1.0);
        }
        let span = span(&series, 2);
        assert_eq!(span.points, 2);
        assert_eq!(span.bounded_by, None);
    }

    #[test]
    fn an_interruption_whose_older_points_are_gone_bounds_nothing() {
        let mut series = series(4);
        push(&mut series, 1, 1.0);
        push(&mut series, 2, 1.0);
        series.interrupt(Timestamp::from_unix_millis(2_500), GapReason::CounterReset);
        for second in 3..=6 {
            push(&mut series, second, 1.0);
        }
        let span = span(&series, 100);
        assert_eq!(span.points, 4);
        assert_eq!(span.bounded_by, None);
    }

    #[test]
    fn an_empty_window_has_no_extent() {
        let series = series(4);
        assert_eq!(Span::observed(&series, &Window::default()), None);
    }

    #[test]
    fn describing_a_span_names_the_series_and_keeps_the_extent() {
        let mut series = series(16);
        for second in 1..=3 {
            push(&mut series, second, 1.0);
        }
        let key = SeriesKey::new("cpu.busy_percent", Labels::single("cpu", "0"));
        let window = span(&series, 3).describe(Subject::of(&key));
        assert_eq!(window.subject.metric, "cpu.busy_percent");
        assert_eq!(window.subject.labels["cpu"], "0");
        assert_eq!(window.from, Timestamp::from_unix_millis(1_000));
        assert_eq!(window.to, Timestamp::from_unix_millis(3_000));
        assert_eq!(window.points, 3);
        assert_eq!(window.bounded_by, None);
    }
}
