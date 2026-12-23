use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};
use sysora_agent::{Liveness, StatusFile};
use sysora_tool::{
    Capability, Cost, Descriptor, EvidenceRef, Execution, ObjectSchema, Origin, RiskClass, Schema,
    Sensitivity, Tool, ToolError, ToolOutput,
};

#[derive(Debug)]
pub struct StatusRead {
    descriptor: Descriptor,
    path: PathBuf,
}

impl StatusRead {
    pub fn new(path: PathBuf) -> Self {
        let descriptor = Descriptor {
            name: "status.read".to_owned(),
            description: "Reads the status file of the agent: whether it runs, how fresh the data is and how many incidents are open.".to_owned(),
            risk: RiskClass::Read,
            cost: Cost::new(1),
            input: Schema::object(ObjectSchema::new()),
            output: Schema::object(
                ObjectSchema::new()
                    .required("version", Schema::text(64), "the version of the agent")
                    .required("running", Schema::boolean(), "whether the agent says it runs")
                    .required("liveness", Schema::choice(&["alive", "stale", "stopped"]), "how fresh the status file is")
                    .required("ticks", Schema::integer(Some(0), None), "rounds of collection so far")
                    .required("updated_at_unix_ms", Schema::integer(Some(0), None), "when the file was written")
                    .required("open_incidents", Schema::integer(Some(0), None), "incidents not yet resolved"),
            ),
            output_sensitivity: Sensitivity::Aggregate,
            idempotent: true,
            reversible: false,
            capability_kinds: vec!["status.read".to_owned()],
            max_output_bytes: 1024,
            timeout: Duration::from_secs(5),
            origin: Origin::Builtin,
        };
        Self { descriptor, path }
    }
}

impl Tool for StatusRead {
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
        let report = StatusFile::new(self.path.clone())
            .read()
            .map_err(|_| ToolError::Failed("the status file cannot be read".to_owned()))?;
        let liveness = match report.liveness(execution.clock.now()) {
            Liveness::Stopped => "stopped",
            Liveness::Stale => "stale",
            Liveness::Alive => "alive",
        };
        let open =
            report.incidents.iter().filter(|incident| incident.resolved_at.is_none()).count();
        let value = json!({
            "version": report.version,
            "running": report.running,
            "liveness": liveness,
            "ticks": report.ticks,
            "updated_at_unix_ms": report.updated_at.as_unix_millis(),
            "open_incidents": open,
        });
        Ok(ToolOutput { value, evidence: vec![EvidenceRef::new("status", "current")] })
    }
}
