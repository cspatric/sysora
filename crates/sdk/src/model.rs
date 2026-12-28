use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

fn lenient<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let value = Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).ok())
}

fn or_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    Ok(lenient::<D, T>(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct HubStatus {
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub uptime_seconds: u64,
    #[serde(default)]
    pub connected_hosts: u64,
    #[serde(default)]
    pub tenants: Option<u64>,
    #[serde(default)]
    pub tenant: Option<String>,
    #[serde(default)]
    pub pin: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct SpoolReport {
    #[serde(default)]
    pub pending_records: u64,
    #[serde(default)]
    pub pending_bytes: u64,
    #[serde(default)]
    pub dropped_records: u64,
    #[serde(default)]
    pub dropped_bytes: u64,
    #[serde(default)]
    pub oldest_pending_ms: u64,
    #[serde(default)]
    pub rejected_records: u64,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct StatusSummary {
    #[serde(default, deserialize_with = "lenient")]
    pub version: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub running: Option<bool>,
    #[serde(default, deserialize_with = "lenient")]
    pub ticks: Option<u64>,
    #[serde(default, deserialize_with = "lenient")]
    pub updated_at: Option<u64>,
    #[serde(default, deserialize_with = "lenient")]
    pub level: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub open_incidents: Option<u64>,
    #[serde(default, deserialize_with = "or_default")]
    pub omitted: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Host {
    pub host_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub last_seen_ms: u64,
    #[serde(default)]
    pub seconds_since_seen: Option<u64>,
    #[serde(default)]
    pub agent_version: String,
    #[serde(default)]
    pub boot_id: String,
    #[serde(default, deserialize_with = "or_default")]
    pub resource: BTreeMap<String, String>,
    #[serde(default, deserialize_with = "lenient")]
    pub spool: Option<SpoolReport>,
    #[serde(default)]
    pub clock_skew_ms: i64,
    #[serde(default, deserialize_with = "lenient")]
    pub status: Option<StatusSummary>,
    #[serde(default)]
    pub status_at_ms: Option<u64>,
    #[serde(default)]
    pub open_incidents: u64,
    #[serde(default)]
    pub credential: String,
    #[serde(default)]
    pub connected: bool,
}

impl Host {
    #[must_use]
    pub fn has_reported(&self) -> bool {
        self.last_seen_ms != 0
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct HostStatus {
    pub host_id: String,
    #[serde(default)]
    pub boot_id: String,
    #[serde(default)]
    pub seq: u64,
    #[serde(default)]
    pub at_ms: u64,
    #[serde(default)]
    pub status: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IncidentState {
    Open,
    Resolved,
    UnresolvedAtRestart,
    #[serde(other)]
    Unknown,
}

impl IncidentState {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Resolved => "resolved",
            Self::UnresolvedAtRestart => "unresolved_at_restart",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct Member {
    #[serde(default)]
    pub finding: String,
    #[serde(default)]
    pub rule: String,
    #[serde(default)]
    pub metric: String,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    #[serde(default)]
    pub severity: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub since: Option<u64>,
    #[serde(default)]
    pub cleared_at: Option<u64>,
    #[serde(default)]
    pub occurrences: Option<u32>,
    #[serde(default)]
    pub last_raised_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct IncidentBody {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub domain: String,
    #[serde(default)]
    pub severity: String,
    #[serde(default)]
    pub peak_severity: String,
    #[serde(default)]
    pub opened_at: Option<u64>,
    #[serde(default)]
    pub updated_at: Option<u64>,
    #[serde(default)]
    pub resolved_at: Option<u64>,
    #[serde(default)]
    pub members: Vec<Member>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct IncidentRecord {
    #[serde(default)]
    pub change: String,
    #[serde(default)]
    pub resource: BTreeMap<String, String>,
    #[serde(default)]
    pub incident: IncidentBody,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Incident {
    pub host_id: String,
    pub id: String,
    pub domain: String,
    pub severity: String,
    pub opened_ms: u64,
    pub updated_ms: u64,
    pub resolved_ms: Option<u64>,
    pub received_ms: u64,
    pub state: IncidentState,
    pub record: Option<IncidentRecord>,
    pub unreadable_detail: Option<Value>,
}

#[derive(Deserialize)]
struct RawIncident {
    host_id: String,
    id: String,
    #[serde(default)]
    domain: String,
    #[serde(default)]
    severity: String,
    #[serde(default)]
    opened_ms: u64,
    #[serde(default)]
    updated_ms: u64,
    #[serde(default)]
    resolved_ms: Option<u64>,
    #[serde(default)]
    received_ms: u64,
    state: IncidentState,
    #[serde(default)]
    detail: Value,
}

impl<'de> Deserialize<'de> for Incident {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawIncident::deserialize(deserializer)?;
        let (record, unreadable_detail) = if raw.detail.is_null() {
            (None, None)
        } else {
            match IncidentRecord::deserialize(&raw.detail) {
                Ok(record) => (Some(record), None),
                Err(_) => (None, Some(raw.detail)),
            }
        };
        Ok(Self {
            host_id: raw.host_id,
            id: raw.id,
            domain: raw.domain,
            severity: raw.severity,
            opened_ms: raw.opened_ms,
            updated_ms: raw.updated_ms,
            resolved_ms: raw.resolved_ms,
            received_ms: raw.received_ms,
            state: raw.state,
            record,
            unreadable_detail,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CaseFile {
    pub host_id: String,
    pub id: String,
    #[serde(default)]
    pub content_type: String,
    #[serde(default)]
    pub content: Value,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct Hypothesis {
    #[serde(default)]
    pub mechanism: String,
    #[serde(default)]
    pub belief: f64,
    #[serde(default)]
    pub supporting: Vec<String>,
    #[serde(default)]
    pub contradicting: Vec<String>,
    #[serde(default)]
    pub falsifying: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct Evidence {
    #[serde(default)]
    pub probe: String,
    #[serde(default)]
    pub fact: String,
    #[serde(default)]
    pub holds: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct ProbeLog {
    #[serde(default)]
    pub probe: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub cost: String,
    #[serde(default)]
    pub elapsed_micros: u64,
    #[serde(default)]
    pub output_bytes: u64,
    #[serde(default)]
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct CaseDocument {
    #[serde(default)]
    pub schema: u32,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub opened_at: Option<u64>,
    #[serde(default)]
    pub trigger: String,
    #[serde(default)]
    pub policy: String,
    #[serde(default)]
    pub table_version: u32,
    #[serde(default)]
    pub stop: Option<String>,
    #[serde(default)]
    pub leading: String,
    #[serde(default)]
    pub leading_belief: f64,
    #[serde(default)]
    pub hypotheses: Vec<Hypothesis>,
    #[serde(default)]
    pub evidence: Vec<Evidence>,
    #[serde(default)]
    pub probes: Vec<ProbeLog>,
    #[serde(default)]
    pub cpu_micros: u64,
    #[serde(default)]
    pub wall_micros: u64,
    #[serde(default)]
    pub limitations: Vec<String>,
    #[serde(default)]
    pub omitted: Vec<String>,
}

impl CaseFile {
    #[must_use]
    pub fn document(&self) -> Option<CaseDocument> {
        if !self.content.is_object() {
            return None;
        }
        CaseDocument::deserialize(&self.content).ok()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HostPage {
    pub hosts: Vec<Host>,
    pub next: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IncidentPage {
    pub incidents: Vec<Incident>,
    pub next: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Listing<T> {
    pub items: Vec<T>,
    pub truncated: bool,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{CaseFile, Host, Incident, IncidentState, StatusSummary};

    #[test]
    fn a_host_row_with_missing_and_odd_fields_still_reads() {
        let host: Host = serde_json::from_value(json!({
            "host_id": "h1",
            "resource": null,
            "spool": "not an object",
            "status": {"version": 5, "ticks": 3, "omitted": "x"},
            "future_field": [1, 2]
        }))
        .unwrap();
        assert_eq!(host.host_id, "h1");
        assert!(host.resource.is_empty());
        assert!(host.spool.is_none());
        assert_eq!(host.status, Some(StatusSummary { ticks: Some(3), ..StatusSummary::default() }));
        assert!(!host.has_reported());
        assert!(serde_json::from_value::<Host>(json!({"name": "no id"})).is_err());
    }

    #[test]
    fn an_incident_keeps_its_members_and_never_hides_a_detail_it_cannot_read() {
        let incident: Incident = serde_json::from_value(json!({
            "host_id": "h1", "id": "memory-1", "state": "something_new",
            "detail": {"change": "opened", "incident": {"id": "memory-1", "members": [
                {"finding": "model/x/y", "rule": "r", "labels": {"a": "b"}, "occurrences": 2},
                {"summary": "plain"}
            ]}}
        }))
        .unwrap();
        assert_eq!(incident.state, IncidentState::Unknown);
        assert!(incident.unreadable_detail.is_none());
        let record = incident.record.unwrap();
        assert_eq!(record.change, "opened");
        assert_eq!(record.incident.members.len(), 2);
        assert_eq!(record.incident.members[0].finding, "model/x/y");
        assert_eq!(record.incident.members[1].summary, "plain");
        let odd: Incident = serde_json::from_value(json!({
            "host_id": "h", "id": "i", "state": "open",
            "detail": {"incident": {"members": [{"summary": 5}]}}
        }))
        .unwrap();
        assert!(odd.record.is_none());
        assert!(odd.unreadable_detail.is_some());
        let broken: Incident = serde_json::from_value(
            json!({"host_id": "h", "id": "i", "state": "open", "detail": 7}),
        )
        .unwrap();
        assert!(broken.record.is_none());
        assert_eq!(broken.unreadable_detail, Some(json!(7)));
        let null: Incident = serde_json::from_value(
            json!({"host_id": "h", "id": "i", "state": "open", "detail": null}),
        )
        .unwrap();
        assert!(null.record.is_none() && null.unreadable_detail.is_none());
    }

    #[test]
    fn a_case_file_exposes_its_document_only_when_the_content_is_an_object() {
        let mut case: CaseFile = serde_json::from_value(json!({
            "host_id": "h", "id": "c", "content_type": "application/json",
            "content": {"schema": 1, "leading": "undetermined", "leading_belief": 0.4,
                        "hypotheses": [{"mechanism": "cpu_throttling", "belief": 0.2, "falsifying": ["a"]}],
                        "evidence": [{"probe": "p", "fact": "f", "holds": true}]}
        }))
        .unwrap();
        let document = case.document().unwrap();
        assert_eq!(document.hypotheses[0].falsifying, ["a"]);
        assert!(document.evidence[0].holds);
        case.content = json!("plain text");
        assert!(case.document().is_none());
        case.content = json!({"schema": 1, "hypotheses": [{"belief": "high"}]});
        assert!(case.document().is_none());
    }
}
