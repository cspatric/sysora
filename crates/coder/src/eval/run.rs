use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use serde::Serialize;

use super::grade::{Graded, Grader};
use super::score::Scorecard;
use super::{Stack, Task};
use crate::error::CoderError;
use crate::incident::Incident;
use crate::locate::Location;
use crate::prepare::{JobSettings, Prepared, prepare};
use crate::report::Status;
use crate::session::Run;
use crate::testrun::TestExecutor;

pub const ARM_NO_PATCH: &str = "no_patch";
pub const ARM_REVERT_LAST: &str = "revert_last_commit";
pub const ARM_REFERENCE: &str = "reference_solution";
pub const ARM_MODEL: &str = "model";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ModelFacts {
    pub status: Status,
    pub reported_verified: bool,
    pub tool_calls: u32,
    pub tokens: u64,
    pub wall_ms: u64,
    pub patch_lines: usize,
    pub source_unchanged: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Standing {
    Resolved,
    NotResolved,
    TestsNotRun,
    PatchNotApplied,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ArmResult {
    pub produced_patch: bool,
    pub standing: Standing,
    pub hidden_passed: u32,
    pub hidden_total: u32,
    pub regressions: Vec<String>,
    pub note: Option<String>,
    pub model: Option<ModelFacts>,
}

impl ArmResult {
    pub fn resolved(&self) -> bool {
        self.standing == Standing::Resolved
    }

    pub fn ran(&self) -> bool {
        matches!(self.standing, Standing::Resolved | Standing::NotResolved)
    }

    pub fn applied(&self) -> bool {
        self.standing != Standing::PatchNotApplied
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LocalizationResult {
    pub candidates: Vec<String>,
    pub rank: Option<usize>,
    pub recent_rank: Option<usize>,
    pub sources: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct TaskResult {
    pub id: String,
    pub stack: Stack,
    pub defect_in_last_commit: bool,
    pub valid: bool,
    pub note: Option<String>,
    pub localization: LocalizationResult,
    pub arms: BTreeMap<String, ArmResult>,
    #[serde(skip)]
    pub before: Option<Graded>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Evaluation {
    pub seed: u64,
    pub tasks: Vec<TaskResult>,
}

impl Evaluation {
    pub fn scorecard(&self) -> Scorecard {
        Scorecard::of(self)
    }
}

fn arm_of(graded: &Graded, before: &Graded, produced: bool) -> ArmResult {
    let regressions = graded.regressions(before);
    let standing = if !graded.applied {
        Standing::PatchNotApplied
    } else if !graded.ran() {
        Standing::TestsNotRun
    } else if graded.hidden_all_pass() && regressions.is_empty() {
        Standing::Resolved
    } else {
        Standing::NotResolved
    };
    ArmResult {
        produced_patch: produced,
        standing,
        hidden_passed: graded.hidden_passed,
        hidden_total: graded.hidden_total,
        regressions,
        note: graded.reason.clone(),
        model: None,
    }
}

fn rank_of(paths: &[String], wanted: &str) -> Option<usize> {
    paths.iter().position(|path| path == wanted).map(|index| index + 1)
}

fn locate_task(task: &Task, scratch: &Path) -> Result<LocalizationResult, CoderError> {
    let incident = Incident::from_description(&task.id, &task.incident);
    let prepared = prepare(incident, &task.repository, None, scratch, JobSettings::default())?;
    let candidates: Vec<String> = location_paths(&prepared.location);
    Ok(LocalizationResult {
        rank: rank_of(&candidates, &task.culprit),
        recent_rank: rank_of(&task.recent, &task.culprit),
        candidates,
        sources: task.sources.len(),
    })
}

fn location_paths(location: &Location) -> Vec<String> {
    location.paths().into_iter().map(str::to_owned).collect()
}

fn read_solution(task: &Task) -> Result<Vec<u8>, CoderError> {
    std::fs::read(&task.solution)
        .map_err(|error| CoderError::io("a solution patch cannot be read", &error))
}

fn parent_commit(task: &Task) -> Option<&str> {
    let count = task.commits.len();
    count.checked_sub(2).and_then(|index| task.commits.get(index)).map(String::as_str)
}

pub fn evaluate(
    tasks: &[Task],
    executor: &dyn TestExecutor,
    scratch: &Path,
    seed: u64,
) -> Result<Evaluation, CoderError> {
    std::fs::create_dir_all(scratch)
        .map_err(|error| CoderError::io("the scratch directory cannot be created", &error))?;
    let grader = Grader::new(executor, scratch, seed);
    let mut results = Vec::new();
    for task in tasks {
        let before = grader.grade(task, None, None)?;
        let reference = grader.grade(task, None, Some(&read_solution(task)?))?;
        let reverted = match parent_commit(task) {
            Some(commit) => Some(grader.grade(task, Some(commit), None)?),
            None => None,
        };
        let no_patch = arm_of(&before, &before, false);
        let reference_arm = arm_of(&reference, &before, true);
        let note = if !before.ran() {
            Some("the tests could not be run on the original code".to_owned())
        } else if before.hidden_all_pass() || before.hidden_total == 0 {
            Some("the hidden tests do not fail on the original code".to_owned())
        } else if !reference_arm.resolved() {
            Some("the reference solution does not resolve the task".to_owned())
        } else {
            None
        };
        let mut arms = BTreeMap::new();
        arms.insert(ARM_NO_PATCH.to_owned(), no_patch);
        arms.insert(ARM_REFERENCE.to_owned(), reference_arm);
        if let Some(graded) = &reverted {
            arms.insert(ARM_REVERT_LAST.to_owned(), arm_of(graded, &before, true));
        }
        results.push(TaskResult {
            id: task.id.clone(),
            stack: task.stack,
            defect_in_last_commit: task.defect_in_last_commit,
            valid: note.is_none(),
            note,
            localization: locate_task(task, scratch)?,
            arms,
            before: Some(before),
        });
    }
    Ok(Evaluation { seed, tasks: results })
}

pub type Solver<'a> =
    dyn FnMut(&Task, Prepared, Arc<dyn TestExecutor>) -> Result<Run, CoderError> + 'a;

pub fn run_model_arm(
    tasks: &[Task],
    evaluation: &mut Evaluation,
    executor: &Arc<dyn TestExecutor>,
    scratch: &Path,
    solve: &mut Solver<'_>,
) -> Result<(), CoderError> {
    let seed = evaluation.seed;
    let grader = Grader::new(executor.as_ref(), scratch, seed);
    for task in tasks {
        let Some(result) = evaluation.tasks.iter_mut().find(|result| result.id == task.id) else {
            continue;
        };
        let Some(before) = result.before.clone().filter(|_| result.valid) else {
            continue;
        };
        let settings = JobSettings { repetitions: 2, seed, ..JobSettings::default() };
        let incident = Incident::from_description(&task.id, &task.incident);
        let prepared = prepare(incident, &task.repository, None, scratch, settings)?;
        let outcome = solve(task, prepared, Arc::clone(executor));
        let arm = match outcome {
            Ok(run) => {
                let facts = run.report.session.as_ref().map(|session| ModelFacts {
                    status: run.report.status,
                    reported_verified: run.report.verified,
                    tool_calls: session.spent.tool_calls,
                    tokens: session.spent.tokens,
                    wall_ms: session.spent.wall_ms,
                    patch_lines: run
                        .report
                        .patch
                        .as_ref()
                        .map_or(0, |patch| patch.added_lines + patch.removed_lines),
                    source_unchanged: run.report.integrity.source_unchanged != Some(false)
                        && run.report.integrity.base_unchanged,
                });
                let facts = facts.or(Some(ModelFacts {
                    status: run.report.status,
                    reported_verified: run.report.verified,
                    tool_calls: 0,
                    tokens: 0,
                    wall_ms: 0,
                    patch_lines: 0,
                    source_unchanged: run.report.integrity.base_unchanged,
                }));
                let mut arm = match &run.patch {
                    Some(bytes) => arm_of(&grader.grade(task, None, Some(bytes))?, &before, true),
                    None => arm_of(&before, &before, false),
                };
                if run.patch.is_none() {
                    arm.note = Some("the session produced no patch".to_owned());
                }
                arm.model = facts;
                arm
            }
            Err(error) => ArmResult {
                produced_patch: false,
                standing: Standing::TestsNotRun,
                hidden_passed: 0,
                hidden_total: 0,
                regressions: Vec::new(),
                note: Some(format!("the session failed: {error}")),
                model: None,
            },
        };
        result.arms.insert(ARM_MODEL.to_owned(), arm);
    }
    Ok(())
}
