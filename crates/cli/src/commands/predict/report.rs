use std::collections::BTreeMap;

use serde::Serialize;
use sysora_observers::Finding;
use sysora_observers::trend::{Answer, Heading, Prediction, Unfitted};
use sysora_telemetry::{SeriesKey, Timestamp, Unit};

use super::explain::Explained;

#[derive(Debug, Serialize)]
pub(super) struct HistoryReport {
    pub files: usize,
    pub rounds: u64,
    pub from: Option<Timestamp>,
    pub to: Option<Timestamp>,
    pub interval_seconds: Option<f64>,
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum LimitSource {
    BuiltIn,
    Option,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub(super) struct LimitReport {
    pub value: f64,
    pub source: LimitSource,
    pub heading: Option<Heading>,
}

#[derive(Debug, Serialize)]
pub(super) struct AgentFinding {
    pub rule: String,
    pub phase: &'static str,
    pub severity: String,
    pub at: Timestamp,
    pub summary: String,
    pub seconds_remaining: Option<f64>,
}

impl AgentFinding {
    pub(super) fn of(finding: &Finding) -> Self {
        Self {
            rule: finding.rule.clone(),
            phase: finding.phase.as_str(),
            severity: finding.severity.to_string(),
            at: finding.at,
            summary: finding.summary.clone(),
            seconds_remaining: finding.evidence.get("seconds_remaining").copied(),
        }
    }
}

#[derive(Debug, Serialize)]
pub(super) struct SeriesReport {
    pub series: String,
    pub metric: String,
    pub labels: BTreeMap<String, String>,
    pub unit: Option<&'static str>,
    pub state: &'static str,
    pub detail: Option<String>,
    pub limit: Option<LimitReport>,
    pub as_of: Option<Timestamp>,
    pub prediction: Option<Prediction>,
    pub unfitted: Option<Unfitted>,
    pub missing: Option<Explained>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub agent: Vec<AgentFinding>,
    #[serde(skip)]
    pub exhausting: bool,
}

#[derive(Debug, Serialize)]
pub(super) struct Report {
    pub history: HistoryReport,
    pub horizon_seconds: u64,
    pub lookback_seconds: u64,
    pub method: &'static str,
    pub series: Vec<SeriesReport>,
    pub exhausting_within_horizon: usize,
    pub notes: Vec<String>,
}

pub(super) fn labels_of(key: &SeriesKey) -> BTreeMap<String, String> {
    key.labels().iter().map(|label| (label.key().to_owned(), label.value().to_owned())).collect()
}

pub(super) fn answered(
    key: &SeriesKey,
    unit: Unit,
    limit: Option<LimitReport>,
    answer: Answer,
    detail: Option<String>,
    as_of: Option<Timestamp>,
) -> SeriesReport {
    let state = answer.state();
    let exhausting = answer.exhausts_within_horizon();
    let (prediction, unfitted) = match answer {
        Answer::Fitted(prediction) => (Some(*prediction), None),
        Answer::Unfitted(unfitted) => (None, Some(unfitted)),
    };
    SeriesReport {
        series: key.to_string(),
        metric: key.name().to_owned(),
        labels: labels_of(key),
        unit: Some(unit.as_str()),
        state,
        detail,
        limit,
        as_of,
        prediction,
        unfitted,
        missing: None,
        agent: Vec::new(),
        exhausting,
    }
}

pub(super) fn missing(pattern: &str, explained: Explained) -> SeriesReport {
    SeriesReport {
        series: pattern.to_owned(),
        metric: pattern.to_owned(),
        labels: BTreeMap::new(),
        unit: None,
        state: "series_missing",
        detail: Some(explained.detail.clone()),
        limit: None,
        as_of: None,
        prediction: None,
        unfitted: None,
        missing: Some(explained),
        agent: Vec::new(),
        exhausting: false,
    }
}
