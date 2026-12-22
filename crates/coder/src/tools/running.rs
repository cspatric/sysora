use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use sysora_tool::{
    Capability, Descriptor, EvidenceRef, Execution, ObjectSchema, RiskClass, Schema, Sensitivity,
    Tool, ToolError, ToolOutput,
};

use super::{RunRecord, Shared, Spec, descriptor, text_argument, to_count};
use crate::parse::TestStatus;
use crate::role::{CAPABILITY_TESTS_READ, CAPABILITY_TESTS_RUN, TOOL_TESTS_LIST, TOOL_TESTS_RUN};
use crate::util::clip;

const MAX_FAILING: usize = 40;

#[derive(Debug)]
pub struct TestsList {
    descriptor: Descriptor,
    shared: Arc<Shared>,
}

impl TestsList {
    pub fn describe() -> Descriptor {
        let spec = Spec {
            name: TOOL_TESTS_LIST,
            description: "Lists the test commands that were discovered in the repository. Each has an id that tests.run accepts. You cannot run anything else.",
            risk: RiskClass::Read,
            cost: 1,
            sensitivity: Sensitivity::Aggregate,
            kinds: &[CAPABILITY_TESTS_READ],
            max_output_bytes: 16 * 1024,
            timeout: Duration::from_secs(5),
            reversible: false,
        };
        let command = ObjectSchema::new()
            .required("id", Schema::text(24), "the id to give to tests.run")
            .required("command", Schema::text(300), "the command line, shown for information")
            .required("runner", Schema::text(24), "the detected test runner")
            .required("source", Schema::text(200), "where the command was discovered");
        let output = ObjectSchema::new()
            .required("commands", Schema::list(Schema::object(command), 20), "the test commands")
            .required(
                "runs_left",
                Schema::integer(Some(0), None),
                "how many test runs this session may still start",
            );
        descriptor(&spec, ObjectSchema::new(), output)
    }

    pub fn new(shared: Arc<Shared>) -> Self {
        Self { descriptor: Self::describe(), shared }
    }
}

impl Tool for TestsList {
    fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }

    fn requirements(&self, _arguments: &Value) -> Result<Vec<Capability>, ToolError> {
        Ok(vec![Capability::any(CAPABILITY_TESTS_READ)])
    }

    fn execute(&self, execution: &Execution<'_>) -> Result<ToolOutput, ToolError> {
        if !execution.handle.holds(CAPABILITY_TESTS_READ) {
            return Err(ToolError::Denied("the grant does not allow listing tests".to_owned()));
        }
        let commands: Vec<Value> = self
            .shared
            .plan
            .commands
            .iter()
            .take(20)
            .map(|command| {
                json!({
                    "id": command.id,
                    "command": self.shared.safe(&command.display(), 300),
                    "runner": format!("{:?}", command.runner).to_lowercase(),
                    "source": self.shared.safe(&command.source, 200),
                })
            })
            .collect();
        let used = self.shared.runs().len();
        let left = usize::try_from(self.shared.max_runs).unwrap_or(0).saturating_sub(used);
        Ok(ToolOutput::new(json!({ "commands": commands, "runs_left": left })))
    }
}

#[derive(Debug)]
pub struct TestsRun {
    descriptor: Descriptor,
    shared: Arc<Shared>,
}

impl TestsRun {
    pub fn describe() -> Descriptor {
        let spec = Spec {
            name: TOOL_TESTS_RUN,
            description: "Runs one discovered test command, by its id, in a sandbox on a fresh copy of the working copy with the changes made so far, and reports which tests passed and failed. The number of runs is limited.",
            risk: RiskClass::Simulate,
            cost: 10,
            sensitivity: Sensitivity::Restricted,
            kinds: &[CAPABILITY_TESTS_RUN],
            max_output_bytes: 32 * 1024,
            timeout: Duration::from_secs(600),
            reversible: false,
        };
        let input =
            ObjectSchema::new().required("test_id", Schema::text(24), "an id given by tests.list");
        let output = ObjectSchema::new()
            .required(
                "run",
                Schema::integer(Some(1), None),
                "the number of this run, cited as run:<number>",
            )
            .required("test_id", Schema::text(24), "the command that ran")
            .required(
                "status",
                Schema::text(16),
                "passed, failed, error, timed_out or not_runnable",
            )
            .required("passed", Schema::integer(Some(0), None), "tests that passed")
            .required("failed", Schema::integer(Some(0), None), "tests that failed")
            .required("skipped", Schema::integer(Some(0), None), "tests that were skipped")
            .required(
                "failing",
                Schema::list(Schema::text(240), MAX_FAILING),
                "the names of the failing tests",
            )
            .required("duration_ms", Schema::integer(Some(0), None), "how long the run took")
            .optional("reason", Schema::text(300), "why the run could not give a result")
            .required("tail", Schema::text(7 * 1024), "the end of the test output")
            .required("runs_left", Schema::integer(Some(0), None), "how many runs remain");
        descriptor(&spec, input, output)
    }

    pub fn new(shared: Arc<Shared>) -> Self {
        Self { descriptor: Self::describe(), shared }
    }
}

impl Tool for TestsRun {
    fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }

    fn requirements(&self, arguments: &Value) -> Result<Vec<Capability>, ToolError> {
        let id = text_argument(arguments, "test_id")?;
        Ok(vec![Capability::new(CAPABILITY_TESTS_RUN, sysora_tool::Scope::names(&[id]))])
    }

    fn execute(&self, execution: &Execution<'_>) -> Result<ToolOutput, ToolError> {
        let id = text_argument(execution.arguments, "test_id")?;
        if !execution.handle.permits(CAPABILITY_TESTS_RUN, id) {
            return Err(ToolError::Denied(format!("the grant does not allow running {id}")));
        }
        let command = self.shared.plan.find(id).ok_or_else(|| {
            ToolError::NotFound(format!("{} is not a discovered test command", clip(id, 40)))
        })?;
        if execution.handle.is_cancelled() {
            return Err(ToolError::Cancelled);
        }
        let _edits = self.shared.edit_guard();
        if self.shared.runs_guard().len() >= usize::try_from(self.shared.max_runs).unwrap_or(0) {
            return Err(ToolError::Denied(format!(
                "the session already used its {} test runs",
                self.shared.max_runs
            )));
        }
        let tree = self
            .shared
            .workspace
            .fresh_copy_of_edits()
            .map_err(|error| ToolError::Failed(clip(&error.to_string(), 200)))?;
        let run = self.shared.executor.run(&tree, command, self.shared.seed);
        drop(tree);
        let failing: Vec<String> = run
            .outcomes()
            .into_iter()
            .filter(|(_, status)| *status == TestStatus::Failed)
            .map(|(name, _)| name)
            .collect();
        let mut runs = self.shared.runs_guard();
        let number = u32::try_from(runs.len()).unwrap_or(u32::MAX).saturating_add(1);
        runs.push(RunRecord {
            number,
            command_id: command.id.clone(),
            status: run.status,
            passed: run.parsed.passed,
            failed: run.parsed.failed,
            skipped: run.parsed.skipped,
            failing: failing.clone(),
            duration_ms: run.duration_ms,
            reason: run.reason.clone(),
        });
        let left = usize::try_from(self.shared.max_runs).unwrap_or(0).saturating_sub(runs.len());
        drop(runs);
        let shown: Vec<String> =
            failing.iter().take(MAX_FAILING).map(|name| self.shared.safe(name, 240)).collect();
        let mut value = json!({
            "run": number,
            "test_id": command.id,
            "status": run.status.label(),
            "passed": to_count(run.parsed.passed),
            "failed": to_count(run.parsed.failed),
            "skipped": to_count(run.parsed.skipped),
            "failing": shown,
            "duration_ms": run.duration_ms,
            "tail": self.shared.safe(&run.tail, 6 * 1024),
            "runs_left": left,
        });
        if let (Some(reason), Some(object)) = (&run.reason, value.as_object_mut()) {
            object.insert("reason".to_owned(), Value::String(self.shared.safe(reason, 300)));
        }
        Ok(ToolOutput::new(value).citing(EvidenceRef::new("run", &number.to_string())))
    }
}
