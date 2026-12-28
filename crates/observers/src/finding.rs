use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use sysora_event_engine::Interruption;
use sysora_telemetry::{SeriesKey, Timestamp};

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warning,
    Critical,
}

impl Severity {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Critical => "critical",
        }
    }
}

impl fmt::Display for Severity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Domain {
    Memory,
    Cpu,
    Storage,
    Network,
    Kernel,
    Container,
    Agent,
    Other,
}

impl Domain {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Memory => "memory",
            Self::Cpu => "cpu",
            Self::Storage => "storage",
            Self::Network => "network",
            Self::Kernel => "kernel",
            Self::Container => "container",
            Self::Agent => "agent",
            Self::Other => "other",
        }
    }

    pub fn from_name(name: &str) -> Self {
        match name {
            "memory" => Self::Memory,
            "cpu" => Self::Cpu,
            "storage" | "disk" | "filesystem" => Self::Storage,
            "network" => Self::Network,
            "kernel" => Self::Kernel,
            "container" | "cgroup" => Self::Container,
            "agent" => Self::Agent,
            _ => Self::Other,
        }
    }
}

impl fmt::Display for Domain {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Raised,
    Updated,
    Cleared,
}

impl Phase {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Raised => "raised",
            Self::Updated => "updated",
            Self::Cleared => "cleared",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Subject {
    pub metric: String,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
}

impl Subject {
    pub fn of(key: &SeriesKey) -> Self {
        let labels = key
            .labels()
            .iter()
            .map(|label| (label.key().to_owned(), label.value().to_owned()))
            .collect();
        Self { metric: key.name().to_owned(), labels }
    }
}

impl fmt::Display for Subject {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.metric)?;
        if self.labels.is_empty() {
            return Ok(());
        }
        formatter.write_str("{")?;
        for (index, (key, value)) in self.labels.iter().enumerate() {
            if index > 0 {
                formatter.write_str(",")?;
            }
            write!(formatter, "{key}=\"{}\"", value.escape_default())?;
        }
        formatter.write_str("}")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceWindow {
    #[serde(flatten)]
    pub subject: Subject,
    pub from: Timestamp,
    pub to: Timestamp,
    pub points: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounded_by: Option<Interruption>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub at: Timestamp,
    pub observer: String,
    pub rule: String,
    pub domain: Domain,
    pub severity: Severity,
    pub phase: Phase,
    #[serde(flatten)]
    pub subject: Subject,
    pub summary: String,
    #[serde(default)]
    pub evidence: BTreeMap<String, f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<EvidenceWindow>,
}

impl Finding {
    pub fn id(&self) -> String {
        format!("{}/{}/{}", self.observer, self.rule, self.subject)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use sysora_event_engine::Interruption;
    use sysora_telemetry::{GapReason, Labels, SeriesKey, Timestamp};

    use super::{Domain, EvidenceWindow, Finding, Phase, Severity, Subject};

    fn finding() -> Finding {
        Finding {
            at: Timestamp::from_unix_millis(5_000),
            observer: "threshold".to_owned(),
            rule: "storage.fs_full".to_owned(),
            domain: Domain::Storage,
            severity: Severity::Critical,
            phase: Phase::Raised,
            subject: Subject::of(&SeriesKey::new("fs.used_percent", Labels::single("mount", "/"))),
            summary: "Filesystem is nearly full".to_owned(),
            evidence: BTreeMap::from([("value".to_owned(), 97.5)]),
            windows: Vec::new(),
        }
    }

    fn window(bounded_by: Option<Interruption>) -> EvidenceWindow {
        EvidenceWindow {
            subject: Subject::of(&SeriesKey::new("fs.used_percent", Labels::single("mount", "/"))),
            from: Timestamp::from_unix_millis(1_000),
            to: Timestamp::from_unix_millis(5_000),
            points: 5,
            bounded_by,
        }
    }

    fn interruption() -> Interruption {
        Interruption { at: Timestamp::from_unix_millis(900), reason: GapReason::CounterReset }
    }

    #[test]
    fn severities_order_from_info_to_critical() {
        assert!(Severity::Info < Severity::Warning);
        assert!(Severity::Warning < Severity::Critical);
    }

    #[test]
    fn domains_parse_from_manifest_names() {
        assert_eq!(Domain::from_name("memory"), Domain::Memory);
        assert_eq!(Domain::from_name("disk"), Domain::Storage);
        assert_eq!(Domain::from_name("cgroup"), Domain::Container);
        assert_eq!(Domain::from_name("anything else"), Domain::Other);
    }

    #[test]
    fn a_subject_copies_the_series_identity() {
        let subject = finding().subject;
        assert_eq!(subject.metric, "fs.used_percent");
        assert_eq!(subject.labels["mount"], "/");
        assert_eq!(subject.to_string(), r#"fs.used_percent{mount="/"}"#);
    }

    #[test]
    fn the_id_names_observer_rule_and_series() {
        assert_eq!(finding().id(), r#"threshold/storage.fs_full/fs.used_percent{mount="/"}"#);
    }

    #[test]
    fn serializes_with_the_subject_flattened() {
        let json = serde_json::to_value(finding()).unwrap();
        assert_eq!(json["metric"], "fs.used_percent");
        assert_eq!(json["labels"]["mount"], "/");
        assert_eq!(json["severity"], "critical");
        assert_eq!(json["phase"], "raised");
        assert_eq!(json["at"], 5_000);
        assert_eq!(json["evidence"]["value"], 97.5);
    }

    #[test]
    fn round_trips_through_json() {
        let original = finding();
        let text = serde_json::to_string(&original).unwrap();
        let parsed: Finding = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed, original);
    }

    #[test]
    fn a_finding_without_windows_has_no_windows_field() {
        let json = serde_json::to_value(finding()).unwrap();
        assert!(json.get("windows").is_none());
    }

    #[test]
    fn a_record_written_before_windows_existed_still_parses() {
        let text = r#"{"at":5000,"observer":"threshold","rule":"storage.fs_full",
            "domain":"storage","severity":"critical","phase":"raised",
            "metric":"fs.used_percent","labels":{"mount":"/"},
            "summary":"Filesystem is nearly full","evidence":{"value":97.5}}"#;
        let parsed: Finding = serde_json::from_str(text).unwrap();
        assert_eq!(parsed.windows, Vec::new());
        assert_eq!(parsed, finding());
    }

    #[test]
    fn a_window_names_its_series_and_its_extent() {
        let mut finding = finding();
        finding.windows = vec![window(None)];
        let json = serde_json::to_value(&finding).unwrap();
        let first = &json["windows"][0];
        assert_eq!(first["metric"], "fs.used_percent");
        assert_eq!(first["labels"]["mount"], "/");
        assert_eq!(first["from"], 1_000);
        assert_eq!(first["to"], 5_000);
        assert_eq!(first["points"], 5);
        assert!(first.get("bounded_by").is_none());
    }

    #[test]
    fn a_window_cut_by_an_interruption_says_which_one() {
        let mut finding = finding();
        finding.windows = vec![window(Some(interruption()))];
        let json = serde_json::to_value(&finding).unwrap();
        assert_eq!(json["windows"][0]["bounded_by"]["at"], 900);
        assert_eq!(json["windows"][0]["bounded_by"]["reason"], "counter_reset");
    }

    #[test]
    fn windows_round_trip_through_json() {
        let mut original = finding();
        original.windows = vec![window(None), window(Some(interruption()))];
        let text = serde_json::to_string(&original).unwrap();
        let parsed: Finding = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed, original);
    }

    #[test]
    fn the_top_level_subject_is_not_confused_with_a_window_subject() {
        let mut original = finding();
        let mut other = window(None);
        other.subject =
            Subject::of(&SeriesKey::new("fs.avail_bytes", Labels::single("mount", "/")));
        original.windows = vec![other];
        let text = serde_json::to_string(&original).unwrap();
        let parsed: Finding = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed.subject.metric, "fs.used_percent");
        assert_eq!(parsed.windows[0].subject.metric, "fs.avail_bytes");
    }
}
