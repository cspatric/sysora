use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct ToleranceRecord {
    pub before_seconds: u32,
    pub after_seconds: u32,
}

#[derive(Clone, Debug, Serialize)]
pub struct RunTable {
    pub agent_namespaces: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct FaultRecord {
    pub id: String,
    pub mechanism: String,
    pub onset: u64,
    pub end: u64,
    pub before_seconds: u32,
    pub after_seconds: u32,
    pub domains: Vec<String>,
    pub entities: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Timeline {
    pub schema: u32,
    pub tolerance: ToleranceRecord,
    pub run: RunTable,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fault: Vec<FaultRecord>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub condition: Vec<toml::Value>,
}

#[derive(Clone, Debug, Serialize)]
pub struct AgentRecord {
    pub version: String,
    pub sha256: String,
    pub config_sha256: String,
    pub namespaces: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct HostRecord {
    pub environment: String,
    pub kernel: String,
    pub cpus: u64,
    pub memory_mib: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load_start: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load_end: Option<f64>,
    pub reliable: bool,
    pub unreliable_reasons: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct GuardRecord {
    pub accepted: Vec<String>,
    pub reasons: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct CostRecord {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_seconds: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_seconds: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peak_rss_kib: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threads: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voluntary_context_switches: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub written_bytes: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Manifest {
    pub schema: u32,
    pub name: String,
    pub status: String,
    pub campaign: String,
    pub scenario: String,
    pub kind: String,
    pub faults: Vec<String>,
    pub mechanisms: Vec<String>,
    pub split: String,
    pub interval_seconds: u32,
    pub seed: u64,
    pub started_at: u64,
    pub finished_at: u64,
    pub lead_seconds: u64,
    pub fault_seconds: u64,
    pub tail_seconds: u64,
    pub agent: AgentRecord,
    pub host: HostRecord,
    pub guard: GuardRecord,
    pub cost: CostRecord,
}

#[cfg(test)]
mod tests {
    use super::{RunTable, Timeline, ToleranceRecord};

    #[test]
    fn a_fault_free_timeline_has_no_fault_table() {
        let timeline = Timeline {
            schema: 1,
            tolerance: ToleranceRecord { before_seconds: 2, after_seconds: 12 },
            run: RunTable { agent_namespaces: vec!["user".to_owned(), "mount".to_owned()] },
            fault: Vec::new(),
            condition: Vec::new(),
        };
        let text = toml::to_string(&timeline).unwrap();
        assert!(text.contains("schema = 1"));
        assert!(text.contains("agent_namespaces = [\"user\", \"mount\"]"));
        assert!(!text.contains("fault"));
        let parsed: toml::Table = toml::from_str(&text).unwrap();
        assert!(parsed.contains_key("tolerance"));
    }
}
