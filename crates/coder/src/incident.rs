use serde::Serialize;
use serde_json::Value;
use sysora_cognition::CaseFile;

use crate::error::CoderError;
use crate::util::clean;

pub const MAX_INCIDENT_BYTES: usize = 64 * 1024;
pub const MAX_LEAVES: usize = 400;
const MAX_ID_BYTES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IncidentOrigin {
    Description,
    CaseFile,
    Document,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Incident {
    pub id: String,
    pub origin: IncidentOrigin,
    pub text: String,
    pub onset_unix_ms: Option<u64>,
    pub truncated: bool,
}

fn bounded(text: &str) -> (String, bool) {
    let cleaned = clean(text.trim(), MAX_INCIDENT_BYTES);
    let truncated = text.trim().len() > MAX_INCIDENT_BYTES;
    (cleaned, truncated)
}

fn name_of(value: &impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(Value::String(text)) => text,
        Ok(other) => other.to_string(),
        Err(_) => "unknown".to_owned(),
    }
}

fn leaves(value: &Value, path: &str, lines: &mut Vec<String>) {
    if lines.len() >= MAX_LEAVES {
        return;
    }
    match value {
        Value::String(text) => lines.push(format!("{path}: {text}")),
        Value::Number(number) => lines.push(format!("{path}: {number}")),
        Value::Bool(flag) => lines.push(format!("{path}: {flag}")),
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                leaves(item, &format!("{path}[{index}]"), lines);
            }
        }
        Value::Object(map) => {
            for (key, item) in map {
                let next = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
                leaves(item, &next, lines);
            }
        }
        Value::Null => {}
    }
}

impl Incident {
    pub fn from_description(id: &str, text: &str) -> Self {
        let (text, truncated) = bounded(text);
        Self {
            id: id.chars().take(MAX_ID_BYTES).collect(),
            origin: IncidentOrigin::Description,
            text,
            onset_unix_ms: None,
            truncated,
        }
    }

    pub fn from_case_file(case: &CaseFile) -> Self {
        let mut lines = vec![format!(
            "case {}: trigger {}; leading mechanism {} with belief {:.2}",
            case.id,
            case.trigger,
            case.leading.as_str(),
            case.leading_belief
        )];
        for hypothesis in &case.hypotheses {
            let supporting: Vec<String> = hypothesis.supporting.iter().map(name_of).collect();
            let contradicting: Vec<String> = hypothesis.contradicting.iter().map(name_of).collect();
            lines.push(format!(
                "hypothesis {} belief {:.2}; supported by {}; contradicted by {}",
                hypothesis.mechanism.as_str(),
                hypothesis.belief,
                supporting.join(", "),
                contradicting.join(", ")
            ));
        }
        for evidence in &case.evidence {
            lines.push(format!(
                "evidence from probe {}: {} {}",
                evidence.probe,
                name_of(&evidence.fact),
                if evidence.holds { "holds" } else { "does not hold" }
            ));
        }
        for limitation in &case.limitations {
            lines.push(format!("limitation: {limitation}"));
        }
        let (text, truncated) = bounded(&lines.join("\n"));
        Self {
            id: case.id.chars().take(MAX_ID_BYTES).collect(),
            origin: IncidentOrigin::CaseFile,
            text,
            onset_unix_ms: Some(case.opened_at.as_unix_millis()),
            truncated,
        }
    }

    pub fn parse(id: &str, input: &[u8]) -> Result<Self, CoderError> {
        if input.len() > 4 * MAX_INCIDENT_BYTES {
            return Err(CoderError::LimitExceeded {
                what: "bytes in the incident input",
                limit: (4 * MAX_INCIDENT_BYTES) as u64,
            });
        }
        let text = String::from_utf8_lossy(input);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err(CoderError::Usage("the incident input is empty".to_owned()));
        }
        if trimmed.starts_with('{') {
            if let Ok(case) = CaseFile::from_json(trimmed) {
                return Ok(Self::from_case_file(&case));
            }
            if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
                let mut lines = Vec::new();
                leaves(&value, "", &mut lines);
                let (body, truncated) = bounded(&lines.join("\n"));
                return Ok(Self {
                    id: id.chars().take(MAX_ID_BYTES).collect(),
                    origin: IncidentOrigin::Document,
                    text: body,
                    onset_unix_ms: None,
                    truncated: truncated || lines.len() >= MAX_LEAVES,
                });
            }
        }
        Ok(Self::from_description(id, trimmed))
    }

    #[must_use]
    pub fn with_onset(mut self, unix_ms: u64) -> Self {
        self.onset_unix_ms = Some(unix_ms);
        self
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use sysora_cognition::{CASE_SCHEMA, CaseFile, CaseScope, Mechanism, TABLE_VERSION};
    use sysora_telemetry::Timestamp;

    use super::{Incident, IncidentOrigin, MAX_INCIDENT_BYTES};

    fn case() -> CaseFile {
        CaseFile {
            schema: CASE_SCHEMA,
            id: "case-7".into(),
            opened_at: Timestamp::from_unix_millis(1_700_000_000_000),
            trigger: "memory near the limit".into(),
            policy: "p".into(),
            table_version: TABLE_VERSION,
            stop: None,
            leading: Mechanism::MemoryCgroupLimit,
            leading_belief: 0.9,
            hypotheses: Vec::new(),
            evidence: Vec::new(),
            probes: Vec::new(),
            cpu_micros: 1,
            wall_micros: 2,
            limitations: vec!["no process data".into()],
            scope: CaseScope::default(),
        }
    }

    #[test]
    fn a_description_is_kept_as_cleaned_untrusted_text() {
        let incident =
            Incident::from_description("inc-1", "  worker crashed\r\nat \u{7}src/pool.py:10  ");
        assert_eq!(incident.origin, IncidentOrigin::Description);
        assert!(!incident.text.contains('\r'));
        assert!(!incident.text.contains('\u{7}'));
        assert!(incident.text.starts_with("worker crashed"));
    }

    #[test]
    fn a_long_description_is_cut_and_says_so() {
        let incident = Incident::from_description("x", &"a".repeat(MAX_INCIDENT_BYTES * 2));
        assert!(incident.truncated);
        assert!(incident.text.len() <= MAX_INCIDENT_BYTES + 8);
    }

    #[test]
    fn a_case_file_is_read_as_facts_and_keeps_its_time() {
        let text = serde_json::to_vec(&case()).unwrap();
        let incident = Incident::parse("ignored", &text).unwrap();
        assert_eq!(incident.origin, IncidentOrigin::CaseFile);
        assert_eq!(incident.id, "case-7");
        assert_eq!(incident.onset_unix_ms, Some(1_700_000_000_000));
        assert!(incident.text.contains("memory_cgroup_limit"));
        assert!(incident.text.contains("limitation: no process data"));
    }

    #[test]
    fn another_json_document_is_flattened_to_its_strings() {
        let value =
            json!({ "diagnosis": { "summary": "pool exhausted in worker", "items": ["a", 3] } });
        let incident = Incident::parse("d", value.to_string().as_bytes()).unwrap();
        assert_eq!(incident.origin, IncidentOrigin::Document);
        assert!(incident.text.contains("diagnosis.summary: pool exhausted in worker"));
        assert!(incident.text.contains("diagnosis.items[1]: 3"));
    }

    #[test]
    fn broken_json_and_plain_text_are_descriptions_and_empty_input_is_refused() {
        let broken = Incident::parse("b", b"{not json at all").unwrap();
        assert_eq!(broken.origin, IncidentOrigin::Description);
        assert!(Incident::parse("e", b"   \n ").is_err());
        assert!(Incident::parse("e", &vec![b'x'; MAX_INCIDENT_BYTES * 5]).is_err());
    }
}
