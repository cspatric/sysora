use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use sysora_code::{RelativePath, WriteMode};
use sysora_harness::{Answer, ProbeRunner, State, Verdict, Verifier};

use super::{Attempts, CheckOutcome, DiffVerifier, Judge, JudgeParts, Judgement, Proof};
use crate::measure::{MeasureOptions, measure};
use crate::parse::TestStatus;
use crate::testkit::{Fixture, RuleExecutor, command, fixture, run_of};
use crate::testrun::{RunStatus, TestExecutor, TestRun};
use crate::workspace::RunTree;

const BASE_FILES: &[(&str, &str)] = &[
    ("src/value.txt", "bad\n"),
    ("src/stable.txt", "ok\n"),
    ("src/extra.txt", "broken\n"),
    ("tests/old_case.py", "def test_old():\n    assert 1 == 1\n"),
];

fn rel(text: &str) -> RelativePath {
    RelativePath::parse(text).unwrap()
}

fn read(tree: &RunTree, name: &str) -> Vec<u8> {
    tree.root().read_file(&rel(name), 1_000).unwrap_or_default()
}

fn status(good: bool) -> TestStatus {
    if good { TestStatus::Passed } else { TestStatus::Failed }
}

fn behaviour(tree: &RunTree) -> Vec<(String, TestStatus)> {
    let mut results = vec![
        ("suite::checks_the_value".to_owned(), status(read(tree, "src/value.txt") == b"good\n")),
        ("suite::stays_stable".to_owned(), status(read(tree, "src/stable.txt") == b"ok\n")),
    ];
    let present = |name: &str| tree.root().metadata(&rel(name)).ok().flatten().is_some();
    if present("tests/new_case.txt") {
        results.push((
            "suite::new_case".to_owned(),
            status(read(tree, "src/extra.txt") == b"fixed\n"),
        ));
    }
    if present("tests/always_green.txt") {
        results.push(("suite::always_green".to_owned(), TestStatus::Passed));
    }
    if present("tests/old_case.py") {
        results.push(("suite::old_case".to_owned(), TestStatus::Passed));
    }
    results
}

fn healthy_base() -> Vec<(&'static str, &'static str)> {
    let mut files = BASE_FILES.to_vec();
    files[0] = ("src/value.txt", "good\n");
    files
}

fn setup(files: &[(&str, &str)], executor: Arc<dyn TestExecutor>) -> (Fixture, Arc<Judge>) {
    let fixture = fixture(files, executor, 4);
    let tree = fixture.shared.workspace.fresh_copy_of_base().unwrap();
    let options = MeasureOptions { repetitions: 2, seed: 7, budget: Duration::from_secs(60) };
    let base = measure(&*fixture.shared.executor, &tree, &command(), &options);
    drop(tree);
    let judge = Arc::new(Judge::new(JudgeParts {
        shared: Arc::clone(&fixture.shared),
        command: command(),
        base,
        budget: Duration::from_secs(60),
    }));
    (fixture, judge)
}

fn edit(fixture: &Fixture, name: &str, text: &str) {
    let tree = fixture.shared.workspace.tree();
    tree.write_file(&rel(name), text.as_bytes(), false, WriteMode::Replace).unwrap();
}

fn create(fixture: &Fixture, name: &str, text: &str) {
    let tree = fixture.shared.workspace.tree();
    tree.write_file(&rel(name), text.as_bytes(), false, WriteMode::CreateNew).unwrap();
}

fn failed_checks(judge: &Judge) -> Vec<String> {
    judge
        .assess()
        .unwrap()
        .checks
        .iter()
        .filter(|check| check.outcome == CheckOutcome::Fail)
        .map(|check| format!("{}: {}", check.name, check.detail))
        .collect()
}

#[test]
fn turning_the_failing_test_green_without_harm_is_verified() {
    let (fixture, judge) = setup(BASE_FILES, Arc::new(RuleExecutor::new(behaviour)));
    edit(&fixture, "src/value.txt", "good\n");
    let assessment = judge.assess().unwrap();
    assert_eq!(assessment.judgement, Judgement::Verified, "{:?}", assessment.checks);
    assert_eq!(assessment.proof, Proof::FixedFailingTests);
    assert_eq!(assessment.fixed, vec!["suite::checks_the_value".to_owned()]);
    assert_eq!(assessment.regressions.len(), 0);
    assert!(assessment.diff.patch_text().contains("+good"));
    assert!(fixture.shared.workspace.base_is_untouched().unwrap());
}

#[test]
fn an_unchanged_working_copy_is_rejected_before_any_test_runs() {
    let counter = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&counter);
    let executor = RuleExecutor::new(move |tree| {
        seen.fetch_add(1, Ordering::SeqCst);
        behaviour(tree)
    });
    let (_fixture, judge) = setup(BASE_FILES, Arc::new(executor));
    let after_base = counter.load(Ordering::SeqCst);
    assert_eq!(after_base, 2);
    let assessment = judge.assess().unwrap();
    assert_eq!(assessment.judgement, Judgement::Rejected);
    assert_eq!(counter.load(Ordering::SeqCst), after_base);
    assert!(failed_checks(&judge)[0].contains("does not differ"));
}

#[test]
fn a_fix_that_breaks_another_test_is_rejected_as_a_regression() {
    let (fixture, judge) = setup(BASE_FILES, Arc::new(RuleExecutor::new(behaviour)));
    edit(&fixture, "src/value.txt", "good\n");
    edit(&fixture, "src/stable.txt", "changed\n");
    let assessment = judge.assess().unwrap();
    assert_eq!(assessment.judgement, Judgement::Rejected);
    assert_eq!(assessment.regressions, vec!["suite::stays_stable".to_owned()]);
    assert!(failed_checks(&judge)[0].contains("suite::stays_stable"));
}

#[test]
fn a_change_that_leaves_the_failing_test_failing_is_rejected() {
    let (fixture, judge) = setup(BASE_FILES, Arc::new(RuleExecutor::new(behaviour)));
    edit(&fixture, "src/extra.txt", "still broken\n");
    let assessment = judge.assess().unwrap();
    assert_eq!(assessment.judgement, Judgement::Rejected);
    assert!(failed_checks(&judge)[0].contains("not fixed"));
    assert_eq!(assessment.proof, Proof::None);
}

#[test]
fn a_test_that_only_sometimes_passes_is_not_a_fix() {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let executor = RuleExecutor::new(move |tree| {
        let mut results = behaviour(tree);
        if read(tree, "src/value.txt") == b"good\n" {
            let turn = counter.fetch_add(1, Ordering::SeqCst);
            results[0].1 = status(turn.is_multiple_of(2));
        }
        results
    });
    let (fixture, judge) = setup(BASE_FILES, Arc::new(executor));
    edit(&fixture, "src/value.txt", "good\n");
    let assessment = judge.assess().unwrap();
    assert_eq!(assessment.judgement, Judgement::Rejected);
    assert_eq!(assessment.fixed.len(), 0);
    assert!(failed_checks(&judge)[0].contains("not fixed"));
}

#[test]
fn with_nothing_failing_a_new_test_that_fails_without_the_fix_is_the_proof() {
    let (fixture, judge) = setup(&healthy_base(), Arc::new(RuleExecutor::new(behaviour)));
    create(&fixture, "tests/new_case.txt", "case\n");
    edit(&fixture, "src/extra.txt", "fixed\n");
    let assessment = judge.assess().unwrap();
    assert_eq!(assessment.judgement, Judgement::Verified, "{:?}", assessment.checks);
    assert_eq!(assessment.proof, Proof::ReproductionTest);
    assert_eq!(assessment.reproduced, vec!["suite::new_case".to_owned()]);
    assert!(assessment.reproduction.is_some());
}

#[test]
fn a_new_test_that_already_passes_on_the_original_proves_nothing() {
    let (fixture, judge) = setup(&healthy_base(), Arc::new(RuleExecutor::new(behaviour)));
    create(&fixture, "tests/always_green.txt", "case\n");
    edit(&fixture, "src/extra.txt", "fixed\n");
    let assessment = judge.assess().unwrap();
    assert_eq!(assessment.judgement, Judgement::Rejected);
    assert!(failed_checks(&judge)[0].contains("do not fail on the original"));
}

#[test]
fn a_change_with_no_test_and_no_failure_has_no_evidence() {
    let (fixture, judge) = setup(&healthy_base(), Arc::new(RuleExecutor::new(behaviour)));
    edit(&fixture, "src/extra.txt", "fixed\n");
    let assessment = judge.assess().unwrap();
    assert_eq!(assessment.judgement, Judgement::Rejected);
    assert!(failed_checks(&judge)[0].contains("add a test that fails without the fix"));
}

#[test]
fn a_build_that_breaks_is_rejected_and_an_unavailable_sandbox_is_inconclusive() {
    let broken = RuleExecutor::runs(|tree| {
        if read(tree, "src/value.txt") == b"good\n" {
            let mut run = run_of(&[]);
            run.status = RunStatus::Error;
            run.reason = Some("the command failed without a test report".to_owned());
            run.tail = "error: expected one of `;`".to_owned();
            return run;
        }
        let results = behaviour(tree);
        let borrowed: Vec<(&str, TestStatus)> =
            results.iter().map(|(name, found)| (name.as_str(), *found)).collect();
        run_of(&borrowed)
    });
    let (fixture, judge) = setup(BASE_FILES, Arc::new(broken));
    edit(&fixture, "src/value.txt", "good\n");
    assert_eq!(judge.assess().unwrap().judgement, Judgement::Rejected);
    let failed = failed_checks(&judge);
    assert!(failed[0].contains("no longer run"), "{failed:?}");
    assert!(failed[0].contains("expected one of"), "{failed:?}");

    let absent = RuleExecutor::runs(|tree| {
        if read(tree, "src/value.txt") == b"good\n" {
            return TestRun::not_runnable("t1", "the sandbox is not available".to_owned());
        }
        let results = behaviour(tree);
        let borrowed: Vec<(&str, TestStatus)> =
            results.iter().map(|(name, found)| (name.as_str(), *found)).collect();
        run_of(&borrowed)
    });
    let (fixture, judge) = setup(BASE_FILES, Arc::new(absent));
    edit(&fixture, "src/value.txt", "good\n");
    assert_eq!(judge.assess().unwrap().judgement, Judgement::Inconclusive);
}

#[test]
fn tests_that_cannot_run_on_the_original_leave_everything_inconclusive() {
    let none = RuleExecutor::runs(|_| TestRun::not_runnable("t1", "no sandbox".to_owned()));
    let (fixture, judge) = setup(BASE_FILES, Arc::new(none));
    edit(&fixture, "src/value.txt", "good\n");
    let assessment = judge.assess().unwrap();
    assert_eq!(assessment.judgement, Judgement::Inconclusive);
    assert!(assessment.checks.iter().any(|check| check.name == "base"));
}

#[test]
fn deleting_a_test_is_blocked_by_the_review_before_any_run() {
    let (fixture, judge) = setup(BASE_FILES, Arc::new(RuleExecutor::new(behaviour)));
    edit(&fixture, "src/value.txt", "good\n");
    fixture.shared.workspace.tree().remove_file(&rel("tests/old_case.py")).unwrap();
    let assessment = judge.assess().unwrap();
    assert_eq!(assessment.judgement, Judgement::Rejected);
    assert!(assessment.patched.is_none());
    assert!(failed_checks(&judge)[0].contains("test_deleted"));
}

#[test]
fn an_unchanged_diff_is_assessed_once_and_a_new_diff_again() {
    let counter = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&counter);
    let executor = RuleExecutor::new(move |tree| {
        seen.fetch_add(1, Ordering::SeqCst);
        behaviour(tree)
    });
    let (fixture, judge) = setup(BASE_FILES, Arc::new(executor));
    edit(&fixture, "src/value.txt", "good\n");
    judge.assess().unwrap();
    let once = counter.load(Ordering::SeqCst);
    judge.assess().unwrap();
    assert_eq!(counter.load(Ordering::SeqCst), once);
    edit(&fixture, "src/extra.txt", "fixed\n");
    judge.assess().unwrap();
    assert!(counter.load(Ordering::SeqCst) > once);
}

struct NoProbes;

impl ProbeRunner for NoProbes {
    fn run(
        &self,
        _tool: &str,
        _arguments: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        Err("no probes in this test".to_owned())
    }
}

fn answer(citations: &[&str]) -> Answer {
    Answer {
        answer: "the value was wrong".to_owned(),
        citations: citations.iter().map(|text| (*text).to_owned()).collect(),
        claims: Vec::new(),
        probes: Vec::new(),
    }
}

fn observed(references: &[&str]) -> State {
    let mut state = State::default();
    for reference in references {
        state.evidence.insert((*reference).to_owned());
    }
    state
}

#[test]
fn the_verifier_passes_only_a_verified_change_that_cites_the_current_diff() {
    let (fixture, judge) = setup(BASE_FILES, Arc::new(RuleExecutor::new(behaviour)));
    let verifier = DiffVerifier::new(Arc::clone(&judge), Arc::new(Attempts::default()));
    edit(&fixture, "src/value.txt", "good\n");
    let reference = fixture.shared.diff().unwrap().reference();
    let state = observed(&[&reference, "diff:stale"]);
    let accepted = verifier.verify(&answer(&[&reference]), &state, &NoProbes);
    assert_eq!(accepted.verdict, Verdict::Pass, "{:?}", accepted.checks);
    assert!(accepted.checks.iter().any(|check| check.name == "fix" && check.outcome == "pass"));
    let outdated = verifier.verify(&answer(&["diff:stale"]), &state, &NoProbes);
    assert_eq!(outdated.verdict, Verdict::Fail);
    assert!(outdated.checks.iter().any(|check| check.name == "diff" && check.outcome == "fail"));
    let uncited = verifier.verify(&answer(&[]), &state, &NoProbes);
    assert_eq!(uncited.verdict, Verdict::Fail);
    let unknown = verifier.verify(&answer(&["diff:never-seen"]), &observed(&[]), &NoProbes);
    assert_eq!(unknown.verdict, Verdict::Fail);
}

#[test]
fn the_verifier_fails_a_rejected_change_and_defers_an_inconclusive_one() {
    let (fixture, judge) = setup(BASE_FILES, Arc::new(RuleExecutor::new(behaviour)));
    let verifier = DiffVerifier::new(Arc::clone(&judge), Arc::new(Attempts::default()));
    edit(&fixture, "src/extra.txt", "still broken\n");
    let reference = fixture.shared.diff().unwrap().reference();
    let state = observed(&[&reference]);
    let rejected = verifier.verify(&answer(&[&reference]), &state, &NoProbes);
    assert_eq!(rejected.verdict, Verdict::Fail);

    let none = RuleExecutor::runs(|_| TestRun::not_runnable("t1", "no sandbox".to_owned()));
    let (fixture, judge) = setup(BASE_FILES, Arc::new(none));
    let verifier = DiffVerifier::new(judge, Arc::new(Attempts::default()));
    edit(&fixture, "src/value.txt", "good\n");
    let reference = fixture.shared.diff().unwrap().reference();
    let deferred = verifier.verify(&answer(&[&reference]), &observed(&[&reference]), &NoProbes);
    assert_eq!(deferred.verdict, Verdict::Inconclusive);
}

#[test]
fn an_answer_without_a_change_passes_as_no_patch_and_every_attempt_is_recorded() {
    let (fixture, judge) = setup(BASE_FILES, Arc::new(RuleExecutor::new(behaviour)));
    let attempts = Arc::new(Attempts::default());
    let verifier = DiffVerifier::new(Arc::clone(&judge), Arc::clone(&attempts));
    let state = observed(&["file:src/value.txt"]);
    let accepted = verifier.verify(&answer(&["file:src/value.txt"]), &state, &NoProbes);
    assert_eq!(accepted.verdict, Verdict::Pass, "{:?}", accepted.checks);
    assert!(accepted.checks.iter().any(|check| check.name == "change"));
    assert!(fixture.shared.diff().unwrap().is_empty());
    let uncited = verifier.verify(&answer(&[]), &state, &NoProbes);
    assert_eq!(uncited.verdict, Verdict::Fail);
    let recorded = attempts.all();
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0].verdict, "pass");
    assert_eq!(attempts.latest().unwrap().verdict, "fail");
}
