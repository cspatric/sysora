use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use sysora_telemetry::{SeriesKey, Timestamp};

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
}

impl Finding {
    pub fn id(&self) -> String {
        format!("{}/{}/{}", self.observer, self.rule, self.subject)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use sysora_telemetry::{Labels, SeriesKey, Timestamp};

    use super::{Domain, Finding, Phase, Severity, Subject};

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
        }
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
}
