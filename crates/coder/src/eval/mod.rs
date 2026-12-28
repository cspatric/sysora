mod blueprints;
mod grade;
mod run;
mod score;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::Serialize;
use sysora_code::{
    Language, ObjectId, PatchLimits, RelativePath, WorkspaceRoot, WriteMode, is_test_path,
};

use crate::copy::{CopyLimits, copy_tree};
use crate::error::CoderError;
use crate::gitwrite::{GitStore, Identity};
use crate::treediff::diff_trees;

pub use blueprints::Stack;
use blueprints::{Kind, blueprint};
pub use grade::{Graded, Grader};
pub use run::{ARM_MODEL, ARM_NO_PATCH, ARM_REFERENCE, ARM_REVERT_LAST, evaluate};
pub use run::{
    ArmResult, Evaluation, LocalizationResult, ModelFacts, Solver, Standing, TaskResult,
    run_model_arm,
};
pub use score::{ArmScore, LocalizationScore, ModelScore, Rate, Scorecard, wilson};

const FIRST_COMMIT_TIME: i64 = 1_700_000_000;
const STEP_SECONDS: i64 = 3_600;

#[derive(Clone, Debug, Serialize)]
pub struct Task {
    pub id: String,
    pub stack: Stack,
    pub incident: String,
    pub culprit: String,
    pub defect_in_last_commit: bool,
    pub repository: PathBuf,
    pub hidden: PathBuf,
    pub solution: PathBuf,
    pub commits: Vec<String>,
    pub sources: Vec<String>,
    pub recent: Vec<String>,
}

fn relative(path: &str) -> Result<RelativePath, CoderError> {
    RelativePath::parse(path)
        .map_err(|error| CoderError::Workspace(format!("a generated path is invalid: {error}")))
}

fn put(directory: &Path, files: &[(&str, &str)]) -> Result<(), CoderError> {
    let root = if directory.is_dir() {
        WorkspaceRoot::open(directory)?
    } else {
        WorkspaceRoot::create(directory)?
    };
    for (path, content) in files {
        root.write_file(&relative(path)?, content.as_bytes(), false, WriteMode::Replace)?;
    }
    Ok(())
}

struct History {
    store: GitStore,
    repository: PathBuf,
    ids: Vec<ObjectId>,
    changed: Vec<Vec<String>>,
}

impl History {
    fn commit(&mut self, files: &[(&str, &str)], message: &str) -> Result<(), CoderError> {
        put(&self.repository, files)?;
        let root = WorkspaceRoot::open(&self.repository)?;
        let tree = self.store.snapshot(&root, &CopyLimits::default())?;
        let time = FIRST_COMMIT_TIME + STEP_SECONDS * i64::try_from(self.ids.len()).unwrap_or(0);
        let id = self.store.commit(
            &tree,
            self.ids.last().map(std::slice::from_ref).unwrap_or_default(),
            &Identity::placeholder(),
            time,
            message,
        )?;
        self.store.set_branch("main", &id)?;
        self.ids.push(id);
        self.changed.push(files.iter().map(|(path, _)| (*path).to_owned()).collect());
        Ok(())
    }
}

fn is_source(path: &str) -> bool {
    let Ok(relative) = RelativePath::parse(path) else {
        return false;
    };
    let extension = path.rsplit_once('.').map(|(_, extension)| extension);
    extension.and_then(Language::from_extension).is_some() && !is_test_path(&relative)
}

fn solution_patch(
    repository: &Path,
    scratch: &Path,
    culprit: &str,
    fixed: &str,
) -> Result<Vec<u8>, CoderError> {
    let head = WorkspaceRoot::open(repository)?;
    let copy = WorkspaceRoot::create(scratch)?;
    let limits = CopyLimits::default();
    copy_tree(&head, &copy, &|name| name == ".git", &limits)?;
    copy.write_file(&relative(culprit)?, fixed.as_bytes(), false, WriteMode::Replace)?;
    let diff = diff_trees(&head, &copy, &PatchLimits::default(), &limits)?;
    Ok(diff.patch)
}

fn build(root: &Path, stack: Stack, kind: Kind) -> Result<Task, CoderError> {
    let plan = blueprint(stack);
    let defect = plan.defect(kind);
    let id = format!("{}-{}", stack.name(), kind.name());
    let directory = root.join(&id);
    let repository = directory.join("repo");
    std::fs::create_dir_all(&repository)
        .map_err(|error| CoderError::io("a generated repository cannot be created", &error))?;
    let mut history = GitStore::init(&repository, "main").map(|store| History {
        store,
        repository: repository.clone(),
        ids: Vec::new(),
        changed: Vec::new(),
    })?;
    history.commit(plan.base, "Add the statistics helpers and their tests")?;
    history.commit(
        &[(defect.culprit, defect.broken)],
        &format!("Simplify the {} helper", kind.name()),
    )?;
    if !kind.defect_is_last() {
        history.commit(plan.unrelated, "Add a label helper")?;
    }
    let hidden = directory.join("hidden");
    put(&hidden, defect.hidden)?;
    let fixed = plan
        .base
        .iter()
        .find(|(path, _)| *path == defect.culprit)
        .map(|(_, content)| *content)
        .ok_or_else(|| CoderError::Workspace("a blueprint has no original culprit".to_owned()))?;
    let scratch = directory.join("solution-tree");
    let patch = solution_patch(&repository, &scratch, defect.culprit, fixed)?;
    std::fs::remove_dir_all(&scratch)
        .map_err(|error| CoderError::io("a scratch tree cannot be removed", &error))?;
    let solution = directory.join("solution.patch");
    std::fs::write(&solution, patch)
        .map_err(|error| CoderError::io("a solution cannot be written", &error))?;
    let head: BTreeSet<&str> = history.changed.iter().flatten().map(String::as_str).collect();
    let sources: Vec<String> =
        head.into_iter().filter(|path| is_source(path)).map(str::to_owned).collect();
    let mut recent: Vec<String> = Vec::new();
    for changed in history.changed.iter().rev() {
        let mut names: Vec<&String> = changed.iter().filter(|path| is_source(path)).collect();
        names.sort();
        for name in names {
            if !recent.contains(name) {
                recent.push(name.clone());
            }
        }
    }
    Ok(Task {
        id,
        stack,
        incident: defect.incident.to_owned(),
        culprit: defect.culprit.to_owned(),
        defect_in_last_commit: kind.defect_is_last(),
        repository,
        hidden,
        solution,
        commits: history.ids.iter().map(ObjectId::to_hex).collect(),
        sources,
        recent,
    })
}

pub fn generate(root: &Path) -> Result<Vec<Task>, CoderError> {
    std::fs::create_dir_all(root)
        .map_err(|error| CoderError::io("the evaluation directory cannot be created", &error))?;
    let mut tasks = Vec::new();
    for stack in Stack::ALL {
        for kind in Kind::ALL {
            tasks.push(build(root, stack, kind)?);
        }
    }
    Ok(tasks)
}
