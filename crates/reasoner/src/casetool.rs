use std::time::Duration;

use serde_json::{Value, json};
use sysora_cognition::CaseFile;
use sysora_redact::Redactor;
use sysora_tool::{
    Capability, Cost, Descriptor, Execution, ObjectSchema, Origin, RiskClass, Schema, Sensitivity,
    Tool, ToolError, ToolOutput,
};

use crate::context::Sanitizer;
use crate::evidence::fact_name;
use crate::role::{CAPABILITY_CASE, TOOL_CASE_READ};

pub const PAGE: usize = 12;
pub const MAX_OFFSET: i64 = 100_000;
pub const SECTIONS: [&str; 4] = ["hypotheses", "facts", "probes", "limitations"];

#[derive(Debug)]
pub struct CaseRead {
    descriptor: Descriptor,
    case: CaseFile,
    redactor: Redactor,
}

impl CaseRead {
    pub fn new(case: CaseFile, redactor: Redactor) -> Self {
        let descriptor = Descriptor {
            name: TOOL_CASE_READ.to_owned(),
            description: "Reads one section of the case file a page at a time: hypotheses, facts, probes or limitations. Use it for what the case data says was omitted.".to_owned(),
            risk: RiskClass::Read,
            cost: Cost::new(1),
            input: Schema::object(
                ObjectSchema::new()
                    .required("section", Schema::choice(&SECTIONS), "the section to read")
                    .optional(
                        "offset",
                        Schema::integer(Some(0), Some(MAX_OFFSET)),
                        "the first entry to return",
                    ),
            ),
            output: Schema::object(
                ObjectSchema::new()
                    .required("section", Schema::choice(&SECTIONS), "the section that was read")
                    .required("offset", Schema::integer(Some(0), None), "the first entry returned")
                    .required("total", Schema::integer(Some(0), None), "how many entries the section holds")
                    .required("more", Schema::boolean(), "whether later entries exist")
                    .required("items", Schema::list(Schema::text(320), PAGE), "the entries as text"),
            ),
            output_sensitivity: Sensitivity::Identifying,
            idempotent: true,
            reversible: false,
            capability_kinds: vec![CAPABILITY_CASE.to_owned()],
            max_output_bytes: 8_192,
            timeout: Duration::from_secs(5),
            origin: Origin::Builtin,
        };
        Self { descriptor, case, redactor }
    }

    fn lines(&self, section: &str) -> Vec<String> {
        let mut sanitizer = Sanitizer::new(&self.redactor);
        let ids = |list: &[sysora_cognition::Fact]| -> String {
            list.iter()
                .map(|fact| format!("fact:{}", fact_name(*fact)))
                .collect::<Vec<_>>()
                .join(",")
        };
        match section {
            "hypotheses" => self
                .case
                .hypotheses
                .iter()
                .map(|hypothesis| {
                    format!(
                        "{} belief={:.3} supporting=[{}] contradicting=[{}] untested=[{}]",
                        hypothesis.mechanism.as_str(),
                        hypothesis.belief,
                        ids(&hypothesis.supporting),
                        ids(&hypothesis.contradicting),
                        ids(&hypothesis.falsifying)
                    )
                })
                .collect(),
            "facts" => self
                .case
                .evidence
                .iter()
                .map(|entry| {
                    format!(
                        "fact:{} holds={} seen_by={}",
                        fact_name(entry.fact),
                        entry.holds,
                        sanitizer.text(&entry.probe)
                    )
                })
                .collect(),
            "probes" => self
                .case
                .probes
                .iter()
                .enumerate()
                .map(|(index, log)| {
                    format!(
                        "probe:{} {} state={:?} cost={:?} elapsed_micros={} output_bytes={}",
                        index + 1,
                        sanitizer.text(&log.probe),
                        log.state,
                        log.cost,
                        log.elapsed_micros,
                        log.output_bytes
                    )
                })
                .collect(),
            _ => self.case.limitations.iter().map(|text| sanitizer.text(text)).collect(),
        }
    }
}

impl Tool for CaseRead {
    fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }

    fn requirements(&self, _arguments: &Value) -> Result<Vec<Capability>, ToolError> {
        Ok(vec![Capability::any(CAPABILITY_CASE)])
    }

    fn execute(&self, execution: &Execution<'_>) -> Result<ToolOutput, ToolError> {
        if !execution.handle.holds(CAPABILITY_CASE) {
            return Err(ToolError::Denied("the grant does not hold case.read".to_owned()));
        }
        let section = execution
            .arguments
            .get("section")
            .and_then(Value::as_str)
            .filter(|name| SECTIONS.contains(name))
            .ok_or_else(|| {
                ToolError::Invalid("section must be one of the listed names".to_owned())
            })?;
        let offset = execution
            .arguments
            .get("offset")
            .and_then(Value::as_u64)
            .map_or(0, |value| usize::try_from(value).unwrap_or(usize::MAX));
        let lines = self.lines(section);
        let items: Vec<String> = lines.iter().skip(offset).take(PAGE).cloned().collect();
        let more = offset.saturating_add(items.len()) < lines.len();
        Ok(ToolOutput::new(json!({
            "section": section,
            "offset": offset.min(lines.len()),
            "total": lines.len(),
            "more": more,
            "items": items,
        })))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use sysora_redact::Redactor;
    use sysora_tool::{CancelToken, Capability, Execution, Handle, ManualClock, Tool, ToolError};

    use super::CaseRead;
    use crate::testing::case;

    fn read(tool: &CaseRead, arguments: &Value, caps: Vec<Capability>) -> Result<Value, ToolError> {
        let handle = Handle::granting("c", caps, CancelToken::new());
        let clock = ManualClock::new(1);
        let execution = Execution { call: "c", arguments, handle: &handle, clock: &clock };
        let output = tool.execute(&execution)?;
        tool.descriptor().output.validate(&output.value).unwrap();
        Ok(output.value)
    }

    #[test]
    fn a_section_is_read_a_page_at_a_time() {
        let mut big = case();
        big.limitations = (0..30).map(|n| format!("limitation number {n}")).collect();
        let tool = CaseRead::new(big, Redactor::default());
        let grant = || vec![Capability::any("case.read")];
        let first = read(&tool, &json!({"section": "limitations"}), grant()).unwrap();
        assert_eq!(first["total"], 30);
        assert_eq!(first["items"].as_array().unwrap().len(), 12);
        assert_eq!(first["more"], true);
        let last = read(&tool, &json!({"section": "limitations", "offset": 24}), grant()).unwrap();
        assert_eq!(last["items"].as_array().unwrap().len(), 6);
        assert_eq!(last["more"], false);
        let facts = read(&tool, &json!({"section": "facts"}), grant()).unwrap();
        assert!(
            facts["items"][0]
                .as_str()
                .unwrap()
                .starts_with("fact:cgroup_memory_near_limit holds=true")
        );
    }

    #[test]
    fn secrets_are_redacted_and_an_unknown_section_or_missing_grant_is_refused() {
        let mut leaky = case();
        leaky.limitations = vec![
            concat!("token sk-ant-", "api03-abcdefghijklmnopqrstuvwxyz0123456789 leaked")
                .to_owned(),
        ];
        let tool = CaseRead::new(leaky, Redactor::default());
        let out =
            read(&tool, &json!({"section": "limitations"}), vec![Capability::any("case.read")])
                .unwrap();
        assert!(!out["items"][0].as_str().unwrap().contains("abcdefghijklmnop"));
        let bad = read(&tool, &json!({"section": "secrets"}), vec![Capability::any("case.read")]);
        assert!(matches!(bad, Err(ToolError::Invalid(_))));
        let denied = read(&tool, &json!({"section": "facts"}), Vec::new());
        assert!(matches!(denied, Err(ToolError::Denied(_))));
    }
}
