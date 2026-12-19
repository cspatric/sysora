use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};
use sysora_agent::StatusFile;
use sysora_tool::{
    Capability, Cost, Descriptor, EvidenceRef, Execution, ObjectSchema, Origin, RiskClass, Schema,
    Sensitivity, Tool, ToolError, ToolOutput,
};

pub const MAX_LISTED: i64 = 50;
const DEFAULT_LISTED: usize = 20;

#[derive(Debug)]
pub struct IncidentsList {
    descriptor: Descriptor,
    path: PathBuf,
}

impl IncidentsList {
    pub fn new(path: PathBuf) -> Self {
        let item = Schema::object(
            ObjectSchema::new()
                .required("id", Schema::text(96), "the identifier of the incident")
                .required("domain", Schema::text(32), "the part of the host it concerns")
                .required("severity", Schema::text(16), "the current severity")
                .required("peak_severity", Schema::text(16), "the highest severity so far")
                .required("opened_at_unix_ms", Schema::integer(Some(0), None), "when it opened")
                .required("resolved", Schema::boolean(), "whether it is resolved")
                .required("members", Schema::integer(Some(0), None), "findings that belong to it"),
        );
        let descriptor = Descriptor {
            name: "incidents.list".to_owned(),
            description: "Lists the incidents that the agent holds in its status file, newest first, without the text of their findings.".to_owned(),
            risk: RiskClass::Read,
            cost: Cost::new(1),
            input: Schema::object(
                ObjectSchema::new()
                    .optional("open_only", Schema::boolean(), "list only incidents that are not resolved")
                    .optional("limit", Schema::integer(Some(1), Some(MAX_LISTED)), "how many to list"),
            ),
            output: Schema::object(
                ObjectSchema::new()
                    .required("total", Schema::integer(Some(0), None), "incidents that match")
                    .required("incidents", Schema::list(item, usize::try_from(MAX_LISTED).unwrap_or(50)), "the newest ones"),
            ),
            output_sensitivity: Sensitivity::Aggregate,
            idempotent: true,
            reversible: false,
            capability_kinds: vec!["status.read".to_owned()],
            max_output_bytes: 16 * 1024,
            timeout: Duration::from_secs(5),
            origin: Origin::Builtin,
        };
        Self { descriptor, path }
    }
}

impl Tool for IncidentsList {
    fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }

    fn requirements(&self, _arguments: &Value) -> Result<Vec<Capability>, ToolError> {
        Ok(vec![Capability::any("status.read")])
    }

    fn execute(&self, execution: &Execution<'_>) -> Result<ToolOutput, ToolError> {
        if !execution.handle.holds("status.read") {
            return Err(ToolError::Denied("the grant does not hold status.read".to_owned()));
        }
        let open_only = execution.arguments["open_only"].as_bool().unwrap_or(false);
        let limit = execution.arguments["limit"]
            .as_u64()
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(DEFAULT_LISTED);
        let report = StatusFile::new(self.path.clone())
            .read()
            .map_err(|_| ToolError::Failed("the status file cannot be read".to_owned()))?;
        let mut matching: Vec<_> = report
            .incidents
            .iter()
            .filter(|incident| !open_only || incident.resolved_at.is_none())
            .collect();
        matching.sort_by(|left, right| {
            right.opened_at.cmp(&left.opened_at).then_with(|| left.id.cmp(&right.id))
        });
        let total = matching.len();
        let listed: Vec<Value> = matching
            .iter()
            .take(limit)
            .map(|incident| {
                json!({
                    "id": incident.id,
                    "domain": incident.domain.as_str(),
                    "severity": incident.severity.as_str(),
                    "peak_severity": incident.peak_severity.as_str(),
                    "opened_at_unix_ms": incident.opened_at.as_unix_millis(),
                    "resolved": incident.resolved_at.is_some(),
                    "members": incident.members.len(),
                })
            })
            .collect();
        let evidence = matching
            .iter()
            .take(limit)
            .map(|incident| EvidenceRef::new("incident", &incident.id))
            .collect();
        Ok(ToolOutput { value: json!({ "total": total, "incidents": listed }), evidence })
    }
}
