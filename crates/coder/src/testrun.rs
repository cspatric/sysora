use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Serialize;
use sysora_sandbox::{Choice, ExitState, HelperCommand, Limits, Request, Sandbox, Settings, Tier};

use crate::parse::{Parsed, TestStatus, parse};
use crate::testplan::{Runner, TestCommand};
use crate::util::{clean, clip};
use crate::workspace::RunTree;

pub const SUITE: &str = "<suite>";
pub const SEED_VARIABLE: &str = "SYSORA_TEST_SEED";
const TAIL_BYTES: usize = 6 * 1024;
const PARSE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Passed,
    Failed,
    Error,
    TimedOut,
    NotRunnable,
}

impl RunStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Error => "error",
            Self::TimedOut => "timed_out",
            Self::NotRunnable => "not_runnable",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TestRun {
    pub command_id: String,
    pub status: RunStatus,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
    pub parsed: Parsed,
    pub reason: Option<String>,
    pub tail: String,
    pub output_truncated: bool,
    pub backend: Option<String>,
    pub tier: Option<String>,
}

impl TestRun {
    pub fn not_runnable(command_id: &str, reason: String) -> Self {
        Self {
            command_id: command_id.to_owned(),
            status: RunStatus::NotRunnable,
            exit_code: None,
            duration_ms: 0,
            parsed: Parsed::default(),
            reason: Some(reason),
            tail: String::new(),
            output_truncated: false,
            backend: None,
            tier: None,
        }
    }

    pub fn usable(&self) -> bool {
        matches!(self.status, RunStatus::Passed | RunStatus::Failed)
    }

    pub fn outcomes(&self) -> BTreeMap<String, TestStatus> {
        if !self.usable() {
            return BTreeMap::new();
        }
        if self.parsed.per_test {
            return self.parsed.tests.iter().map(|test| (test.name.clone(), test.status)).collect();
        }
        let status =
            if self.status == RunStatus::Passed { TestStatus::Passed } else { TestStatus::Failed };
        BTreeMap::from([(SUITE.to_owned(), status)])
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct ExecutorInfo {
    pub kind: String,
    pub tier: Option<String>,
    pub backend: Option<String>,
    pub notes: Vec<String>,
}

pub trait TestExecutor: Send + Sync + std::fmt::Debug {
    fn run(&self, tree: &RunTree, command: &TestCommand, seed: u64) -> TestRun;
    fn info(&self) -> ExecutorInfo;
}

#[derive(Clone, Debug)]
pub struct RunSettings {
    pub limits: Limits,
    pub env: BTreeMap<String, String>,
    pub extra_read_only: Vec<PathBuf>,
    pub aliases: BTreeMap<String, String>,
    pub tier: Tier,
    pub use_cgroup: bool,
}

impl Default for RunSettings {
    fn default() -> Self {
        let limits = Limits {
            wall_time_secs: 300,
            cpu_time_secs: 600,
            max_processes: 512,
            max_output_bytes: 4 * 1024 * 1024,
            tmp_bytes: 512 * 1024 * 1024,
            ..Limits::default()
        };
        Self {
            limits,
            env: BTreeMap::new(),
            extra_read_only: Vec::new(),
            aliases: BTreeMap::new(),
            tier: Tier::Namespace,
            use_cgroup: true,
        }
    }
}

pub fn build_argv(command: &TestCommand, aliases: &BTreeMap<String, String>) -> Vec<String> {
    let mut argv = command.argv.clone();
    if let Some(first) = argv.first_mut()
        && let Some(replacement) = aliases.get(first.as_str())
    {
        first.clone_from(replacement);
    }
    match command.runner {
        Runner::Pytest => argv.push("-v".to_owned()),
        Runner::Unittest => {
            if !argv.iter().any(|word| word == "-v") {
                argv.push("-v".to_owned());
            }
        }
        Runner::GoTest => {
            if let Some(position) = argv.iter().position(|word| word == "test") {
                argv.insert(position + 1, "-v".to_owned());
                argv.insert(position + 1, "-count=1".to_owned());
            }
        }
        Runner::Maven => argv.insert(1, "-B".to_owned()),
        Runner::Gradle => argv.push("--console=plain".to_owned()),
        Runner::Cargo | Runner::Node | Runner::Make | Runner::Other => {}
    }
    match &command.directory {
        Some(directory) => {
            let mut wrapped = vec!["env".to_owned(), "-C".to_owned(), directory.clone()];
            wrapped.extend(argv);
            wrapped
        }
        None => argv,
    }
}

pub fn build_env(settings: &RunSettings, seed: u64) -> BTreeMap<String, String> {
    let mut env = Settings::default().env;
    for (name, value) in [
        ("NO_COLOR", "1".to_owned()),
        ("PYTHONHASHSEED", (seed % 4_294_967_295).to_string()),
        ("PYTHONDONTWRITEBYTECODE", "1".to_owned()),
        ("PYTHONUNBUFFERED", "1".to_owned()),
        ("CARGO_NET_OFFLINE", "true".to_owned()),
        ("CARGO_TERM_COLOR", "never".to_owned()),
        (SEED_VARIABLE, seed.to_string()),
    ] {
        env.insert(name.to_owned(), value);
    }
    for (name, value) in &settings.env {
        env.insert(name.clone(), value.clone());
    }
    env
}

pub fn classify(exit: &ExitState, parsed: &Parsed) -> (RunStatus, Option<String>) {
    match exit {
        ExitState::SpawnFailed { message } => (
            RunStatus::NotRunnable,
            Some(format!("the command could not be started in the sandbox: {}", clip(message, 200))),
        ),
        ExitState::TimedOut => {
            (RunStatus::TimedOut, Some("the run exceeded its wall-clock limit".to_owned()))
        }
        ExitState::Signaled { signal } => (
            RunStatus::Error,
            Some(format!("the run was killed by signal {signal} (limits or a crash)")),
        ),
        ExitState::Exited { code: 127 } => (
            RunStatus::NotRunnable,
            Some(
                "the program was not found inside the sandbox; the sandbox sees only /usr, /bin and the \
                 paths granted with --read-only, so add the toolchain directory, a PATH value or a \
                 program alias"
                    .to_owned(),
            ),
        ),
        ExitState::Exited { code: 0 } if parsed.failed == 0 => (RunStatus::Passed, None),
        ExitState::Exited { code: 0 } => (RunStatus::Failed, None),
        ExitState::Exited { code } => {
            if parsed.failed > 0 {
                (RunStatus::Failed, None)
            } else if parsed.recognized() && parsed.per_test {
                let reason = if parsed.tests.is_empty() {
                    format!("exit code {code} and no test ran: a build, collection or setup error")
                } else {
                    format!("exit code {code} although no test failed")
                };
                (RunStatus::Error, Some(reason))
            } else {
                (RunStatus::Failed, None)
            }
        }
    }
}

#[derive(Debug)]
pub struct SandboxExecutor {
    sandbox: Sandbox,
    settings: RunSettings,
}

impl SandboxExecutor {
    pub fn new(sandbox: Sandbox, settings: RunSettings) -> Self {
        Self { sandbox, settings }
    }

    pub fn detect(helper: HelperCommand, settings: RunSettings) -> Self {
        Self::new(Sandbox::detect(helper), settings)
    }

    pub fn available(&self) -> bool {
        self.sandbox.report().best_tier().is_some_and(|best| best >= self.settings.tier)
    }

    pub fn settings(&self) -> &RunSettings {
        &self.settings
    }
}

impl TestExecutor for SandboxExecutor {
    fn run(&self, tree: &RunTree, command: &TestCommand, seed: u64) -> TestRun {
        let request = Request {
            argv: build_argv(command, &self.settings.aliases),
            workspace: tree.path().to_path_buf(),
            settings: Settings {
                limits: self.settings.limits.clone(),
                env: build_env(&self.settings, seed),
                extra_read_only: self.settings.extra_read_only.clone(),
                ..Settings::default()
            },
        };
        let choice = Choice {
            required_tier: self.settings.tier,
            backend: None,
            use_cgroup: self.settings.use_cgroup,
        };
        let result = match self.sandbox.run(&request, &choice) {
            Ok(result) => result,
            Err(error) => return TestRun::not_runnable(&command.id, error.to_string()),
        };
        let mut combined = String::new();
        combined.push_str(clip(&result.stdout.text, PARSE_BYTES).as_str());
        combined.push('\n');
        combined.push_str(clip(&result.stderr.text, PARSE_BYTES).as_str());
        let parsed = parse(&combined);
        let (status, reason) = classify(&result.exit, &parsed);
        let exit_code = match result.exit {
            ExitState::Exited { code } => Some(code),
            _ => None,
        };
        let start = combined.len().saturating_sub(TAIL_BYTES);
        let mut boundary = start;
        while boundary < combined.len() && !combined.is_char_boundary(boundary) {
            boundary += 1;
        }
        TestRun {
            command_id: command.id.clone(),
            status,
            exit_code,
            duration_ms: result.duration_ms,
            parsed,
            reason,
            tail: clean(&combined[boundary..], TAIL_BYTES + 8),
            output_truncated: result.stdout.truncated || result.stderr.truncated,
            backend: Some(result.backend.label().to_owned()),
            tier: Some(result.tier.label().to_owned()),
        }
    }

    fn info(&self) -> ExecutorInfo {
        let report = self.sandbox.report();
        let backend = sysora_sandbox::Backend::ALL
            .iter()
            .find(|backend| report.is_available(**backend))
            .map(|backend| backend.label().to_owned());
        ExecutorInfo {
            kind: "sandbox".to_owned(),
            tier: report.best_tier().map(|tier| tier.label().to_owned()),
            backend,
            notes: report.notes.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use sysora_sandbox::ExitState;

    use super::{RunSettings, RunStatus, SEED_VARIABLE, build_argv, build_env, classify};
    use crate::parse::{Parsed, parse};
    use crate::testplan::{Runner, TestCommand};

    fn command(argv: &[&str], runner: Runner, directory: Option<&str>) -> TestCommand {
        TestCommand {
            id: "t0".to_owned(),
            argv: argv.iter().map(|word| (*word).to_owned()).collect(),
            directory: directory.map(str::to_owned),
            runner,
            source: "m".to_owned(),
            evidence: "e".to_owned(),
        }
    }

    #[test]
    fn arguments_get_runner_flags_aliases_and_a_directory_wrapper_from_code_only() {
        let aliases = BTreeMap::from([("python".to_owned(), "python3".to_owned())]);
        let pytest =
            build_argv(&command(&["python", "-m", "pytest"], Runner::Pytest, None), &aliases);
        assert_eq!(pytest, ["python3", "-m", "pytest", "-v"]);
        let go = build_argv(
            &command(&["go", "test", "./..."], Runner::GoTest, Some("svc")),
            &BTreeMap::new(),
        );
        assert_eq!(go, ["env", "-C", "svc", "go", "test", "-count=1", "-v", "./..."]);
        let maven = build_argv(&command(&["mvn", "test"], Runner::Maven, None), &BTreeMap::new());
        assert_eq!(maven, ["mvn", "-B", "test"]);
        let cargo = build_argv(&command(&["cargo", "test"], Runner::Cargo, None), &BTreeMap::new());
        assert_eq!(cargo, ["cargo", "test"]);
    }

    #[test]
    fn the_environment_carries_the_seed_and_operator_values_win() {
        let mut settings = RunSettings::default();
        settings.env.insert("PATH".to_owned(), "/opt/tools/bin:/usr/bin".to_owned());
        let env = build_env(&settings, 77);
        assert_eq!(env[SEED_VARIABLE], "77");
        assert_eq!(env["PYTHONHASHSEED"], "77");
        assert_eq!(env["PATH"], "/opt/tools/bin:/usr/bin");
        assert_eq!(env["HOME"], "/work");
    }

    #[test]
    fn exit_states_map_to_run_statuses() {
        let none = Parsed::default();
        let passed = parse("test a ... ok\n");
        let failed = parse("test a ... FAILED\n");
        let cases = [
            (ExitState::Exited { code: 0 }, &passed, RunStatus::Passed),
            (ExitState::Exited { code: 0 }, &none, RunStatus::Passed),
            (ExitState::Exited { code: 101 }, &failed, RunStatus::Failed),
            (ExitState::Exited { code: 1 }, &none, RunStatus::Failed),
            (ExitState::Exited { code: 101 }, &passed, RunStatus::Error),
            (ExitState::Exited { code: 127 }, &none, RunStatus::NotRunnable),
            (ExitState::TimedOut, &none, RunStatus::TimedOut),
            (ExitState::Signaled { signal: 9 }, &none, RunStatus::Error),
            (ExitState::SpawnFailed { message: "x".to_owned() }, &none, RunStatus::NotRunnable),
        ];
        for (exit, parsed, expected) in cases {
            assert_eq!(classify(&exit, parsed).0, expected, "{exit:?}");
        }
        assert!(
            classify(&ExitState::Exited { code: 127 }, &none).1.unwrap().contains("--read-only")
        );
    }
}
