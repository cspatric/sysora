use std::path::Path;
use std::sync::Arc;

use serde_json::Value;
use sysora_tool::{CancelToken, Execution, Handle, ManualClock, Tool, ToolError, ToolOutput};

use crate::copy::CopyLimits;
use crate::parse::{Parsed, TestResult, TestStatus};
use crate::review::ReviewOptions;
use crate::role::Role;
use crate::source::Source;
use crate::testplan::{Runner, TestCommand, TestPlan};
use crate::testrun::{ExecutorInfo, RunStatus, TestExecutor, TestRun};
use crate::tools::{Shared, SharedParts};
use crate::workspace::{RunTree, Workspace};

pub const COMMAND_ID: &str = "t1";

pub fn write_files(directory: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let path = directory.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, text).unwrap();
    }
}

pub fn command() -> TestCommand {
    TestCommand {
        id: COMMAND_ID.to_owned(),
        argv: vec!["cargo".to_owned(), "test".to_owned()],
        directory: None,
        runner: Runner::Cargo,
        source: "Cargo.toml".to_owned(),
        evidence: "test".to_owned(),
    }
}

pub fn run_of(results: &[(&str, TestStatus)]) -> TestRun {
    let tests: Vec<TestResult> = results
        .iter()
        .map(|(name, status)| TestResult { name: (*name).to_owned(), status: *status })
        .collect();
    let count = |wanted: TestStatus| tests.iter().filter(|test| test.status == wanted).count();
    let parsed = Parsed {
        format: Some(crate::parse::OutputFormat::Libtest),
        per_test: true,
        passed: count(TestStatus::Passed),
        failed: count(TestStatus::Failed),
        skipped: count(TestStatus::Skipped),
        tests,
        truncated: false,
    };
    let status = if parsed.failed > 0 { RunStatus::Failed } else { RunStatus::Passed };
    TestRun {
        command_id: COMMAND_ID.to_owned(),
        status,
        exit_code: Some(i32::from(parsed.failed > 0)),
        duration_ms: 5,
        parsed,
        reason: None,
        tail: "test output tail".to_owned(),
        output_truncated: false,
        backend: Some("fake".to_owned()),
        tier: Some("fake".to_owned()),
    }
}

type Rule = dyn Fn(&RunTree) -> TestRun + Send + Sync;

pub struct RuleExecutor {
    rule: Box<Rule>,
}

impl RuleExecutor {
    pub fn new(
        rule: impl Fn(&RunTree) -> Vec<(String, TestStatus)> + Send + Sync + 'static,
    ) -> Self {
        Self::runs(move |tree| {
            let results = rule(tree);
            let borrowed: Vec<(&str, TestStatus)> =
                results.iter().map(|(name, status)| (name.as_str(), *status)).collect();
            run_of(&borrowed)
        })
    }

    pub fn runs(rule: impl Fn(&RunTree) -> TestRun + Send + Sync + 'static) -> Self {
        Self { rule: Box::new(rule) }
    }

    pub fn reading(file: &'static str, wanted: &'static str) -> Self {
        Self::new(move |tree| {
            let path = sysora_code::RelativePath::parse(file).unwrap();
            let found = tree.root().read_file(&path, 1_000).unwrap_or_default();
            let status =
                if found == wanted.as_bytes() { TestStatus::Passed } else { TestStatus::Failed };
            vec![("suite::checks_the_value".to_owned(), status)]
        })
    }
}

impl std::fmt::Debug for RuleExecutor {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("RuleExecutor").finish_non_exhaustive()
    }
}

impl TestExecutor for RuleExecutor {
    fn run(&self, tree: &RunTree, _command: &TestCommand, _seed: u64) -> TestRun {
        (self.rule)(tree)
    }

    fn info(&self) -> ExecutorInfo {
        ExecutorInfo { kind: "rule".to_owned(), tier: None, backend: None, notes: Vec::new() }
    }
}

pub struct Fixture {
    pub original: tempfile::TempDir,
    pub _parent: tempfile::TempDir,
    pub shared: Arc<Shared>,
}

pub fn fixture(files: &[(&str, &str)], executor: Arc<dyn TestExecutor>, max_runs: u32) -> Fixture {
    fixture_with(files, executor, max_runs, ReviewOptions::default())
}

pub fn fixture_with(
    files: &[(&str, &str)],
    executor: Arc<dyn TestExecutor>,
    max_runs: u32,
    review: ReviewOptions,
) -> Fixture {
    let original = tempfile::tempdir().unwrap();
    write_files(original.path(), files);
    fixture_in(original, executor, max_runs, review)
}

pub fn fixture_in(
    original: tempfile::TempDir,
    executor: Arc<dyn TestExecutor>,
    max_runs: u32,
    review: ReviewOptions,
) -> Fixture {
    let parent = tempfile::tempdir().unwrap();
    let source = Source::open(original.path(), None).unwrap();
    let workspace = Workspace::create(parent.path(), &source, &CopyLimits::default()).unwrap();
    let plan = TestPlan { commands: vec![command()], ..TestPlan::default() };
    let shared = Arc::new(Shared::new(SharedParts {
        workspace,
        source,
        plan,
        executor,
        review,
        seed: 7,
        max_runs,
    }));
    Fixture { original, _parent: parent, shared }
}

pub fn handle_for(role: &Role) -> Handle {
    let grant = role.grant("test", &[COMMAND_ID.to_owned()]).unwrap();
    Handle::granting("c", grant.capabilities.clone(), CancelToken::new())
}

pub fn invoke(
    tool: &dyn Tool,
    handle: &Handle,
    arguments: &Value,
) -> Result<ToolOutput, ToolError> {
    tool.descriptor()
        .input
        .validate(arguments)
        .map_err(|error| ToolError::Invalid(error.to_string()))?;
    for requirement in tool.requirements(arguments)? {
        if !handle.capabilities().iter().any(|held| held.covers(&requirement)) {
            return Err(ToolError::Denied(format!("the grant lacks {}", requirement.kind)));
        }
    }
    let clock = ManualClock::new(1);
    let execution = Execution { call: "c", arguments, handle, clock: &clock };
    let output = tool.execute(&execution)?;
    if let Err(error) = tool.descriptor().output.validate(&output.value) {
        panic!("the output of {} breaks its schema: {error}", tool.descriptor().name);
    }
    Ok(output)
}
