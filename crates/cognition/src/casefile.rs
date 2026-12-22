use serde::{Deserialize, Serialize};
use sysora_probes::{CostClass, ProbeState};
use sysora_telemetry::Timestamp;
use thiserror::Error;

use crate::belief::{Evidence, Hypothesis};
use crate::investigate::StopReason;
use crate::mechanism::Mechanism;

pub const CASE_SCHEMA: u32 = 1;
pub const MAX_CASE_BYTES: usize = 65_536;
pub const MAX_LOGGED_PROBES: usize = 64;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProbeLog {
    pub probe: String,
    pub state: ProbeState,
    pub cost: CostClass,
    pub elapsed_micros: u64,
    pub output_bytes: usize,
    pub sources: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CaseFile {
    pub schema: u32,
    pub id: String,
    pub opened_at: Timestamp,
    pub trigger: String,
    pub policy: String,
    pub table_version: u32,
    pub stop: Option<StopReason>,
    pub leading: Mechanism,
    pub leading_belief: f64,
    pub hypotheses: Vec<Hypothesis>,
    pub evidence: Vec<Evidence>,
    pub probes: Vec<ProbeLog>,
    pub cpu_micros: u64,
    pub wall_micros: u64,
    pub limitations: Vec<String>,
}

#[derive(Debug, Error)]
pub enum CaseError {
    #[error("the case file has schema {found} and this build reads schema {CASE_SCHEMA}")]
    Schema { found: u32 },
    #[error("the case file is larger than {MAX_CASE_BYTES} bytes")]
    TooLarge,
    #[error("the case file is not valid: {0}")]
    Invalid(#[from] serde_json::Error),
}

impl CaseFile {
    pub fn to_json(&self) -> Result<String, CaseError> {
        let text = serde_json::to_string(self)?;
        if text.len() > MAX_CASE_BYTES {
            return Err(CaseError::TooLarge);
        }
        Ok(text)
    }

    pub fn from_json(text: &str) -> Result<Self, CaseError> {
        if text.len() > MAX_CASE_BYTES {
            return Err(CaseError::TooLarge);
        }
        let case: Self = serde_json::from_str(text)?;
        if case.schema != CASE_SCHEMA {
            return Err(CaseError::Schema { found: case.schema });
        }
        Ok(case)
    }

    pub fn summary(&self) -> String {
        format!(
            "{} ({:.0}%) after {} probes, {}",
            self.leading.as_str(),
            self.leading_belief * 100.0,
            self.probes.len(),
            self.stop.map_or("open", StopReason::as_str)
        )
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::Timestamp;

    use super::{CASE_SCHEMA, CaseError, CaseFile};
    use crate::mechanism::{Mechanism, TABLE_VERSION};

    fn sample() -> CaseFile {
        CaseFile {
            schema: CASE_SCHEMA,
            id: "case-1".into(),
            opened_at: Timestamp::from_unix_millis(5),
            trigger: "incident".into(),
            policy: "p".into(),
            table_version: TABLE_VERSION,
            stop: None,
            leading: Mechanism::Undetermined,
            leading_belief: 0.4,
            hypotheses: Vec::new(),
            evidence: Vec::new(),
            probes: Vec::new(),
            cpu_micros: 1,
            wall_micros: 2,
            limitations: Vec::new(),
        }
    }

    #[test]
    fn a_case_file_round_trips_and_summarizes() {
        let case = sample();
        let text = case.to_json().unwrap();
        assert_eq!(CaseFile::from_json(&text).unwrap(), case);
        assert!(case.summary().contains("undetermined (40%)"));
    }

    #[test]
    fn another_schema_and_an_oversized_file_are_refused() {
        let mut case = sample();
        case.schema = 9;
        let text = serde_json::to_string(&case).unwrap();
        assert!(matches!(CaseFile::from_json(&text), Err(CaseError::Schema { found: 9 })));
        let mut big = sample();
        big.limitations = vec!["x".repeat(1_000); 100];
        assert!(matches!(big.to_json(), Err(CaseError::TooLarge)));
        assert!(CaseFile::from_json(&"x".repeat(70_000)).is_err());
    }
}
