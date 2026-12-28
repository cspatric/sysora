use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use sysora_observers::{Finding, IncidentEvent};

use crate::{JsonLinesSink, SinkConfig, SinkError};

pub type Resource = BTreeMap<String, String>;

pub const RECORD_SCHEMA: u32 = 2;

const fn legacy_schema() -> u32 {
    1
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Header {
    #[serde(default = "legacy_schema")]
    pub schema: u32,
    #[serde(default)]
    pub boot_id: String,
    #[serde(default)]
    pub seq: u64,
}

impl Header {
    pub fn new(boot_id: impl Into<String>, seq: u64) -> Self {
        Self { schema: RECORD_SCHEMA, boot_id: boot_id.into(), seq }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "record", rename_all = "snake_case")]
pub enum Record {
    Finding {
        #[serde(flatten)]
        header: Header,
        resource: Resource,
        #[serde(flatten)]
        finding: Finding,
    },
    Incident {
        #[serde(flatten)]
        header: Header,
        resource: Resource,
        #[serde(flatten)]
        event: IncidentEvent,
    },
    Shadow {
        #[serde(flatten)]
        header: Header,
        resource: Resource,
        #[serde(flatten)]
        finding: Finding,
    },
}

impl Record {
    pub fn header(&self) -> &Header {
        match self {
            Self::Finding { header, .. }
            | Self::Incident { header, .. }
            | Self::Shadow { header, .. } => header,
        }
    }
}

pub trait Sink: Send {
    fn name(&self) -> &str;

    fn publish(&mut self, records: &[Record]) -> Result<(), SinkError>;

    fn flush(&mut self) -> Result<(), SinkError> {
        Ok(())
    }

    fn detail(&self) -> Option<serde_json::Value> {
        None
    }
}

impl SinkConfig {
    pub fn build(&self) -> Result<Box<dyn Sink>, SinkError> {
        match self {
            Self::Stdout {} => Ok(Box::new(JsonLinesSink::stdout())),
            Self::File { path, max_bytes, keep } => {
                Ok(Box::new(JsonLinesSink::file(path, *max_bytes, *keep)?))
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct MemorySink {
    records: Arc<Mutex<Vec<Record>>>,
}

impl MemorySink {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn records(&self) -> Vec<Record> {
        self.records.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn take(&self) -> Vec<Record> {
        std::mem::take(&mut *self.records.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Sink for MemorySink {
    fn name(&self) -> &'static str {
        "memory"
    }

    fn publish(&mut self, records: &[Record]) -> Result<(), SinkError> {
        self.records.lock().unwrap_or_else(PoisonError::into_inner).extend_from_slice(records);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use sysora_observers::{
        Domain, Finding, Incident, IncidentChange, IncidentEvent, Phase, Severity, Subject,
    };
    use sysora_telemetry::Timestamp;

    use super::{Header, MemorySink, RECORD_SCHEMA, Record, Resource, Sink};
    use crate::{SinkConfig, SinkError};

    fn finding() -> Finding {
        Finding {
            at: Timestamp::from_unix_millis(1_000),
            observer: "threshold".to_owned(),
            rule: "memory.high_usage".to_owned(),
            domain: Domain::Memory,
            severity: Severity::Warning,
            phase: Phase::Raised,
            subject: Subject { metric: "mem.used_percent".to_owned(), labels: BTreeMap::new() },
            summary: "Memory usage is high".to_owned(),
            evidence: BTreeMap::from([("value".to_owned(), 93.0)]),
            windows: Vec::new(),
        }
    }

    fn resource() -> Resource {
        BTreeMap::from([("host.name".to_owned(), "node-1".to_owned())])
    }

    fn header() -> Header {
        Header::new("boot-a", 7)
    }

    #[test]
    fn records_carry_the_schema_version_the_boot_and_the_sequence() {
        let record = Record::Finding { header: header(), resource: resource(), finding: finding() };
        let json = serde_json::to_value(&record).unwrap();
        assert_eq!(json["schema"], RECORD_SCHEMA);
        assert_eq!(json["boot_id"], "boot-a");
        assert_eq!(json["seq"], 7);
        assert_eq!(record.header(), &header());
    }

    #[test]
    fn a_record_written_before_the_schema_was_versioned_reads_as_schema_one() {
        let record = Record::Finding { header: header(), resource: resource(), finding: finding() };
        let mut json = serde_json::to_value(&record).unwrap();
        let object = json.as_object_mut().unwrap();
        for key in ["schema", "boot_id", "seq"] {
            object.remove(key);
        }
        let parsed: Record = serde_json::from_value(json).unwrap();
        assert_eq!(parsed.header(), &Header { schema: 1, boot_id: String::new(), seq: 0 });
    }

    #[test]
    fn finding_records_flatten_the_finding_next_to_the_resource() {
        let record = Record::Finding { header: header(), resource: resource(), finding: finding() };
        let json = serde_json::to_value(&record).unwrap();
        assert_eq!(json["record"], "finding");
        assert_eq!(json["resource"]["host.name"], "node-1");
        assert_eq!(json["rule"], "memory.high_usage");
        assert_eq!(json["metric"], "mem.used_percent");
        assert_eq!(json["evidence"]["value"], 93.0);
    }

    #[test]
    fn records_round_trip_through_json() {
        let incident = Incident {
            id: "memory-1000".to_owned(),
            domain: Domain::Memory,
            severity: Severity::Warning,
            peak_severity: Severity::Warning,
            opened_at: Timestamp::from_unix_millis(1_000),
            updated_at: Timestamp::from_unix_millis(1_000),
            resolved_at: None,
            members: Vec::new(),
        };
        for record in [
            Record::Finding { header: header(), resource: resource(), finding: finding() },
            Record::Incident {
                header: header(),
                resource: resource(),
                event: IncidentEvent { change: IncidentChange::Opened, incident },
            },
        ] {
            let text = serde_json::to_string(&record).unwrap();
            let parsed: Record = serde_json::from_str(&text).unwrap();
            assert_eq!(parsed, record);
        }
    }

    #[test]
    fn a_stdout_configuration_builds_a_stdout_sink() {
        let sink = SinkConfig::Stdout {}.build().unwrap();
        assert_eq!(sink.name(), "stdout");
    }

    #[test]
    fn a_file_configuration_builds_a_sink_that_writes_json_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("records.jsonl");
        let config = SinkConfig::File { path: path.clone(), max_bytes: 1_048_576, keep: 2 };
        let mut sink = config.build().unwrap();
        sink.publish(&[Record::Finding {
            header: header(),
            resource: resource(),
            finding: finding(),
        }])
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 1);
        let parsed: Record = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(
            parsed,
            Record::Finding { header: header(), resource: resource(), finding: finding() }
        );
    }

    #[test]
    fn a_file_configuration_pointing_nowhere_writable_fails_to_build() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("file");
        std::fs::write(&blocker, "x").unwrap();
        let config =
            SinkConfig::File { path: blocker.join("records.jsonl"), max_bytes: 1_024, keep: 1 };
        assert!(matches!(config.build(), Err(SinkError::Write { .. })));
    }

    #[test]
    fn the_memory_sink_collects_and_hands_out_records() {
        let mut sink = MemorySink::new();
        let handle = sink.clone();
        sink.publish(&[Record::Finding {
            header: header(),
            resource: resource(),
            finding: finding(),
        }])
        .unwrap();
        assert_eq!(handle.records().len(), 1);
        assert_eq!(handle.take().len(), 1);
        assert_eq!(handle.records(), Vec::new());
        assert_eq!(sink.name(), "memory");
    }
}
