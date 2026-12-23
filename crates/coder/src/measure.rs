use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::parse::TestStatus;
use crate::testplan::TestCommand;
use crate::testrun::{RunStatus, TestExecutor, TestRun};
use crate::workspace::RunTree;

pub const MAX_REPETITIONS: u32 = 20;

#[derive(Clone, Debug)]
pub struct MeasureOptions {
    pub repetitions: u32,
    pub seed: u64,
    pub budget: Duration,
}

impl Default for MeasureOptions {
    fn default() -> Self {
        Self { repetitions: 3, seed: 1, budget: Duration::from_secs(600) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Passing,
    Failing,
    Flaky,
    Skipped,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TestVerdict {
    pub verdict: Verdict,
    pub passes: u32,
    pub failures: u32,
    pub skips: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reliability {
    Complete,
    Degraded,
    Unusable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RunSummary {
    pub repetition: u32,
    pub seed: u64,
    pub status: RunStatus,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
    pub passed: usize,
    pub failed: usize,
    pub skipped: usize,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Measurement {
    pub command_id: String,
    pub requested: u32,
    pub executed: u32,
    pub usable: u32,
    pub seed: u64,
    pub reliability: Reliability,
    pub budget_exhausted: bool,
    pub runs: Vec<RunSummary>,
    pub tests: BTreeMap<String, TestVerdict>,
    pub sample: Option<TestRun>,
    pub reason: Option<String>,
    pub total_ms: u64,
}

impl Measurement {
    pub fn failing(&self) -> Vec<&str> {
        self.tests
            .iter()
            .filter(|(_, found)| found.verdict == Verdict::Failing)
            .map(|(name, _)| name.as_str())
            .collect()
    }

    pub fn flaky(&self) -> Vec<&str> {
        self.tests
            .iter()
            .filter(|(_, found)| found.verdict == Verdict::Flaky)
            .map(|(name, _)| name.as_str())
            .collect()
    }

    pub fn passing(&self) -> Vec<&str> {
        self.tests
            .iter()
            .filter(|(_, found)| found.verdict == Verdict::Passing)
            .map(|(name, _)| name.as_str())
            .collect()
    }

    pub fn is_reproduced(&self) -> bool {
        self.reliability != Reliability::Unusable && !self.failing().is_empty()
    }
}

fn summarize(repetition: u32, seed: u64, run: &TestRun) -> RunSummary {
    RunSummary {
        repetition,
        seed,
        status: run.status,
        exit_code: run.exit_code,
        duration_ms: run.duration_ms,
        passed: run.parsed.passed,
        failed: run.parsed.failed,
        skipped: run.parsed.skipped,
        reason: run.reason.clone(),
    }
}

fn verdict_of(passes: u32, failures: u32) -> Verdict {
    match (passes > 0, failures > 0) {
        (true, true) => Verdict::Flaky,
        (false, true) => Verdict::Failing,
        (true, false) => Verdict::Passing,
        (false, false) => Verdict::Skipped,
    }
}

pub fn measure(
    executor: &dyn TestExecutor,
    tree: &RunTree,
    command: &TestCommand,
    options: &MeasureOptions,
) -> Measurement {
    let requested = options.repetitions.clamp(1, MAX_REPETITIONS);
    let started = Instant::now();
    let mut runs = Vec::new();
    let mut counts: BTreeMap<String, (u32, u32, u32)> = BTreeMap::new();
    let mut sample: Option<TestRun> = None;
    let mut usable = 0_u32;
    let mut budget_exhausted = false;
    let mut first_reason: Option<String> = None;
    for index in 0..requested {
        if index > 0 && started.elapsed() >= options.budget {
            budget_exhausted = true;
            break;
        }
        let seed = options.seed.wrapping_add(u64::from(index));
        let run = executor.run(tree, command, seed);
        runs.push(summarize(index, seed, &run));
        if first_reason.is_none() {
            first_reason.clone_from(&run.reason);
        }
        if run.usable() {
            usable += 1;
            for (name, status) in run.outcomes() {
                let entry = counts.entry(name).or_default();
                match status {
                    TestStatus::Passed => entry.0 += 1,
                    TestStatus::Failed => entry.1 += 1,
                    TestStatus::Skipped => entry.2 += 1,
                }
            }
        }
        let keep = sample.is_none()
            || run.status == RunStatus::Failed
                && sample.as_ref().is_some_and(|held| held.status != RunStatus::Failed);
        let stop = run.status == RunStatus::NotRunnable || (index >= 1 && usable == 0);
        if keep {
            sample = Some(run);
        }
        if stop {
            break;
        }
    }
    let executed = u32::try_from(runs.len()).unwrap_or(u32::MAX);
    let reliability = if usable == 0 {
        Reliability::Unusable
    } else if usable == executed && !budget_exhausted {
        Reliability::Complete
    } else {
        Reliability::Degraded
    };
    let tests = counts
        .into_iter()
        .map(|(name, (passes, failures, skips))| {
            (name, TestVerdict { verdict: verdict_of(passes, failures), passes, failures, skips })
        })
        .collect();
    let total_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    Measurement {
        command_id: command.id.clone(),
        requested,
        executed,
        usable,
        seed: options.seed,
        reliability,
        budget_exhausted,
        runs,
        tests,
        sample,
        reason: if usable == 0 { first_reason } else { None },
        total_ms,
    }
}

#[cfg(test)]
pub(crate) mod support {
    use std::sync::Mutex;

    use crate::parse::{Parsed, TestResult, TestStatus};
    use crate::testplan::{Runner, TestCommand};
    use crate::testrun::{ExecutorInfo, RunStatus, TestExecutor, TestRun};
    use crate::workspace::RunTree;

    pub fn command() -> TestCommand {
        TestCommand {
            id: "t1".to_owned(),
            argv: vec!["cargo".to_owned(), "test".to_owned()],
            directory: None,
            runner: Runner::Cargo,
            source: "Cargo.toml".to_owned(),
            evidence: "test".to_owned(),
        }
    }

    pub fn run_with(results: &[(&str, TestStatus)]) -> TestRun {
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
            command_id: "t1".to_owned(),
            status,
            exit_code: Some(i32::from(parsed.failed > 0)),
            duration_ms: 5,
            parsed,
            reason: None,
            tail: String::new(),
            output_truncated: false,
            backend: Some("fake".to_owned()),
            tier: Some("fake".to_owned()),
        }
    }

    #[derive(Debug)]
    pub struct Scripted {
        queue: Mutex<Vec<TestRun>>,
        fallback: TestRun,
    }

    impl Scripted {
        pub fn new(queue: Vec<TestRun>, fallback: TestRun) -> Self {
            let mut reversed = queue;
            reversed.reverse();
            Self { queue: Mutex::new(reversed), fallback }
        }
    }

    impl TestExecutor for Scripted {
        fn run(&self, _tree: &RunTree, _command: &TestCommand, _seed: u64) -> TestRun {
            let mut queue = self.queue.lock().unwrap();
            queue.pop().unwrap_or_else(|| self.fallback.clone())
        }

        fn info(&self) -> ExecutorInfo {
            ExecutorInfo {
                kind: "scripted".to_owned(),
                tier: None,
                backend: None,
                notes: Vec::new(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sysora_code::{RelativePath, WriteMode};

    use super::support::{Scripted, command, run_with};
    use super::{MeasureOptions, Reliability, Verdict, measure};
    use crate::copy::CopyLimits;
    use crate::parse::TestStatus::{Failed, Passed};
    use crate::source::Source;
    use crate::testrun::{RunStatus, TestRun};
    use crate::workspace::Workspace;

    fn tree() -> (tempfile::TempDir, crate::workspace::RunTree) {
        let directory = tempfile::tempdir().unwrap();
        let repo = directory.path().join("repo");
        let root = sysora_code::WorkspaceRoot::create(&repo).unwrap();
        root.write_file(
            &RelativePath::parse("a.txt").unwrap(),
            b"x\n",
            false,
            WriteMode::CreateNew,
        )
        .unwrap();
        let source = Source::open(&repo, None).unwrap();
        let workspace =
            Workspace::create(&directory.path().join("ws"), &source, &CopyLimits::default())
                .unwrap();
        let run = workspace.fresh_copy_of_edits().unwrap();
        std::mem::forget(workspace);
        (directory, run)
    }

    #[test]
    fn a_test_that_fails_every_time_is_failing_and_one_that_alternates_is_flaky() {
        let (_guard, tree) = tree();
        let executor = Scripted::new(
            vec![
                run_with(&[("a", Failed), ("b", Passed), ("c", Passed)]),
                run_with(&[("a", Failed), ("b", Failed), ("c", Passed)]),
                run_with(&[("a", Failed), ("b", Passed), ("c", Passed)]),
            ],
            run_with(&[]),
        );
        let found = measure(&executor, &tree, &command(), &MeasureOptions::default());
        assert_eq!(found.executed, 3);
        assert_eq!(found.reliability, Reliability::Complete);
        assert_eq!(found.tests["a"].verdict, Verdict::Failing);
        assert_eq!(found.tests["b"].verdict, Verdict::Flaky);
        assert_eq!(found.tests["c"].verdict, Verdict::Passing);
        assert_eq!(found.failing(), vec!["a"]);
        assert_eq!(found.flaky(), vec!["b"]);
        assert!(found.is_reproduced());
        assert_eq!(found.sample.as_ref().unwrap().status, RunStatus::Failed);
    }

    #[test]
    fn a_program_that_cannot_run_stops_after_one_repetition_and_says_why() {
        let (_guard, tree) = tree();
        let missing = TestRun::not_runnable("t1", "the program was not found".to_owned());
        let executor = Scripted::new(Vec::new(), missing);
        let found = measure(&executor, &tree, &command(), &MeasureOptions::default());
        assert_eq!(found.executed, 1);
        assert_eq!(found.reliability, Reliability::Unusable);
        assert_eq!(found.reason.as_deref(), Some("the program was not found"));
        assert!(!found.is_reproduced());
    }

    #[test]
    fn the_time_budget_cuts_repetitions_and_marks_the_result_degraded() {
        let (_guard, tree) = tree();
        let executor = Scripted::new(Vec::new(), run_with(&[("a", Passed)]));
        let options = MeasureOptions { repetitions: 5, seed: 3, budget: Duration::ZERO };
        let found = measure(&executor, &tree, &command(), &options);
        assert_eq!(found.executed, 1);
        assert!(found.budget_exhausted);
        assert_eq!(found.reliability, Reliability::Degraded);
        assert_eq!(found.seed, 3);
    }

    #[test]
    fn repetitions_are_clamped_and_seeds_differ_per_repetition() {
        let (_guard, tree) = tree();
        let executor = Scripted::new(Vec::new(), run_with(&[("a", Passed)]));
        let options = MeasureOptions { repetitions: 0, seed: 9, budget: Duration::from_secs(60) };
        assert_eq!(measure(&executor, &tree, &command(), &options).executed, 1);
        let many = MeasureOptions { repetitions: 4, seed: 9, budget: Duration::from_secs(60) };
        let found = measure(&executor, &tree, &command(), &many);
        let seeds: Vec<u64> = found.runs.iter().map(|run| run.seed).collect();
        assert_eq!(seeds, vec![9, 10, 11, 12]);
    }
}
