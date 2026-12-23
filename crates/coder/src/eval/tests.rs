use std::sync::Arc;

use super::blueprints::{Kind, Stack, blueprint};
use super::run::{ARM_MODEL, ARM_NO_PATCH, ARM_REFERENCE, ARM_REVERT_LAST};
use super::{Rate, Task, evaluate, generate, run_model_arm, wilson};
use crate::parse::TestStatus;
use crate::report::Status;
use crate::report::sample::report;
use crate::session::Run;
use crate::testkit::RuleExecutor;
use crate::testrun::TestExecutor;

fn rule_executor() -> RuleExecutor {
    RuleExecutor::new(|tree| {
        let broken = Stack::ALL.iter().any(|stack| {
            Kind::ALL.iter().any(|kind| {
                let defect = blueprint(*stack).defect(*kind);
                std::fs::read_to_string(tree.path().join(defect.culprit))
                    .is_ok_and(|text| text == defect.broken)
            })
        });
        vec![
            ("suite::visible_one".to_owned(), TestStatus::Passed),
            (
                "suite::hidden_the_boundary_holds".to_owned(),
                if broken { TestStatus::Failed } else { TestStatus::Passed },
            ),
            ("suite::hidden_the_rest_still_works".to_owned(), TestStatus::Passed),
        ]
    })
}

fn tasks(directory: &std::path::Path) -> Vec<Task> {
    generate(directory).unwrap()
}

#[test]
fn generated_repositories_have_history_hidden_tests_and_a_working_solution() {
    let directory = tempfile::tempdir().unwrap();
    let tasks = tasks(directory.path());
    assert_eq!(tasks.len(), 6);
    for task in &tasks {
        let expected = if task.defect_in_last_commit { 2 } else { 3 };
        assert_eq!(task.commits.len(), expected, "{}", task.id);
        assert!(task.repository.join(".git/HEAD").is_file());
        assert!(std::fs::read_dir(&task.hidden).unwrap().count() > 0);
        let patch = std::fs::read_to_string(&task.solution).unwrap();
        assert!(patch.contains(&format!("--- a/{}", task.culprit)), "{patch}");
        assert!(task.sources.contains(&task.culprit));
        let first = &task.recent[0];
        assert_eq!(first == &task.culprit, task.defect_in_last_commit, "{}: {first}", task.id);
        assert!(task.incident.len() > 20);
    }
    let names: Vec<&str> = tasks.iter().map(|task| task.id.as_str()).collect();
    assert_eq!(
        names,
        [
            "rust-window",
            "rust-limits",
            "python-window",
            "python-limits",
            "javascript-window",
            "javascript-limits"
        ]
    );
}

#[test]
fn the_baselines_the_reference_and_the_locator_are_scored_against_hidden_tests() {
    let directory = tempfile::tempdir().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let tasks = tasks(directory.path());
    let executor = rule_executor();
    let evaluation = evaluate(&tasks, &executor, scratch.path(), 7).unwrap();
    assert!(evaluation.tasks.iter().all(|task| task.valid), "{:?}", evaluation.tasks[0].note);
    let card = evaluation.scorecard();
    let arm = |name: &str| card.arms.iter().find(|arm| arm.arm == name).unwrap();
    assert_eq!(arm(ARM_NO_PATCH).resolved.hits.to_bits(), 0.0_f64.to_bits());
    assert_eq!(arm(ARM_REFERENCE).resolved.of, 6);
    assert_eq!(arm(ARM_REFERENCE).resolved.hits.to_bits(), 6.0_f64.to_bits());
    assert_eq!(arm(ARM_REVERT_LAST).resolved.hits.to_bits(), 3.0_f64.to_bits());
    assert_eq!(
        arm(ARM_REVERT_LAST).resolved_when_defect_is_in_the_last_commit.rate.to_bits(),
        1.0_f64.to_bits()
    );
    assert_eq!(
        arm(ARM_REVERT_LAST).resolved_when_defect_is_earlier.hits.to_bits(),
        0.0_f64.to_bits()
    );
    assert!(card.model.is_none());
    let locator = card.localization.iter().find(|score| score.method == "coder_locator").unwrap();
    assert_eq!(locator.hit_at_5.of, 6);
    assert!(
        locator.hit_at_5.hits >= 5.0,
        "{:?}",
        evaluation
            .tasks
            .iter()
            .map(|task| (&task.id, &task.localization.candidates))
            .collect::<Vec<_>>()
    );
    let recent = card
        .localization
        .iter()
        .find(|score| score.method == "most_recently_changed_files")
        .unwrap();
    assert_eq!(recent.hit_at_1.hits.to_bits(), 3.0_f64.to_bits());
    let text = card.render(&evaluation);
    assert!(text.contains("model: not run") && text.contains("revert_last_commit"));
}

#[test]
fn a_task_whose_hidden_tests_already_pass_is_not_scored() {
    let directory = tempfile::tempdir().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let tasks = tasks(directory.path());
    let always_green =
        RuleExecutor::new(|_| vec![("suite::hidden_everything".to_owned(), TestStatus::Passed)]);
    let evaluation = evaluate(&tasks, &always_green, scratch.path(), 1).unwrap();
    assert!(evaluation.tasks.iter().all(|task| !task.valid));
    assert!(evaluation.tasks[0].note.as_deref().unwrap().contains("do not fail"));
    assert_eq!(evaluation.scorecard().valid_tasks, 0);
}

fn claimed(status: Status) -> Run {
    let mut found = report("a scripted answer");
    found.status = status;
    found.verified = status == Status::Verified;
    Run { report: found, patch: None }
}

#[test]
fn a_model_arm_is_graded_by_the_hidden_tests_and_not_by_what_the_model_claims() {
    let directory = tempfile::tempdir().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let tasks = tasks(directory.path());
    let executor: Arc<dyn TestExecutor> = Arc::new(rule_executor());
    let mut evaluation = evaluate(&tasks, executor.as_ref(), scratch.path(), 3).unwrap();
    let mut index = 0;
    let mut solve = |task: &Task, _prepared, _executor| {
        index += 1;
        let mut run = match index {
            1..=3 => claimed(Status::Verified),
            4 => claimed(Status::Unverified),
            _ => claimed(Status::NoPatch),
        };
        run.patch = match index {
            1 | 2 | 4 => Some(std::fs::read(&task.solution).unwrap()),
            3 => Some(b"--- /dev/null\n+++ b/NOTES.txt\n@@ -0,0 +1 @@\n+nothing useful\n".to_vec()),
            5 => Some(b"--- a/missing.txt\n+++ b/missing.txt\n@@ -1 +1 @@\n-a\n+b\n".to_vec()),
            _ => None,
        };
        Ok(run)
    };
    run_model_arm(&tasks, &mut evaluation, &executor, scratch.path(), &mut solve).unwrap();
    let card = evaluation.scorecard();
    let model = card.model.clone().unwrap();
    assert_eq!(model.sessions, 6);
    assert_eq!(model.reported_verified, 3);
    assert_eq!(model.verified_and_resolved, 2);
    assert_eq!(model.verified_but_not_resolved, 1);
    assert_eq!(model.resolved_but_not_verified, 1);
    assert_eq!(model.no_patch, 2);
    let arm = card.arms.iter().find(|arm| arm.arm == ARM_MODEL).unwrap();
    assert_eq!(arm.resolved.hits.to_bits(), 3.0_f64.to_bits());
    assert_eq!(arm.patches, 5);
    let results: Vec<(&str, bool, bool)> = evaluation
        .tasks
        .iter()
        .map(|task| {
            let arm = &task.arms[ARM_MODEL];
            (task.id.as_str(), arm.applied(), arm.resolved())
        })
        .collect();
    assert_eq!(results[4], ("javascript-window", false, false), "{results:?}");
    assert!(card.render(&evaluation).contains("model: 6 sessions"));
}

#[test]
fn the_interval_of_a_small_sample_is_wide_and_stays_inside_zero_and_one() {
    let (low, high) = wilson(0.0, 6);
    assert!(low.abs() < 1e-9 && high > 0.3 && high < 0.5, "{high}");
    let (low, high) = wilson(6.0, 6);
    assert!(low > 0.5 && (high - 1.0).abs() < 1e-9, "{low}");
    let (low, high) = wilson(3.0, 6);
    assert!(low < 0.5 && high > 0.5);
    assert_eq!(wilson(0.0, 0), (0.0, 1.0));
    assert_eq!(Rate::new(0.0, 0).rate.to_bits(), 0.0_f64.to_bits());
}
