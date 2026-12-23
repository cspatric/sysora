use std::collections::BTreeSet;
use std::path::Path;

use serde::Serialize;
use sysora_code::{
    ApplyOptions, EntryKind, PatchLimits, WalkLimits, WorkspaceRoot, WriteMode, apply_patch,
    parse_patch,
};

use super::Task;
use crate::copy::CopyLimits;
use crate::error::CoderError;
use crate::parse::TestStatus;
use crate::source::Source;
use crate::testplan::plan;
use crate::testrun::{RunStatus, TestExecutor};
use crate::workspace::Workspace;

const HIDDEN_MARK: &str = "hidden";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Graded {
    pub applied: bool,
    pub status: RunStatus,
    pub hidden_total: u32,
    pub hidden_passed: u32,
    pub visible_passed: BTreeSet<String>,
    pub visible_failed: Vec<String>,
    pub reason: Option<String>,
}

impl Graded {
    pub fn ran(&self) -> bool {
        self.applied && matches!(self.status, RunStatus::Passed | RunStatus::Failed)
    }

    pub fn hidden_all_pass(&self) -> bool {
        self.ran() && self.hidden_total > 0 && self.hidden_passed == self.hidden_total
    }

    pub fn regressions(&self, before: &Self) -> Vec<String> {
        before.visible_passed.difference(&self.visible_passed).cloned().collect()
    }

    fn unapplied(reason: String) -> Self {
        Self {
            applied: false,
            status: RunStatus::NotRunnable,
            hidden_total: 0,
            hidden_passed: 0,
            visible_passed: BTreeSet::new(),
            visible_failed: Vec::new(),
            reason: Some(reason),
        }
    }
}

#[derive(Debug)]
pub struct Grader<'a> {
    executor: &'a dyn TestExecutor,
    scratch: &'a Path,
    seed: u64,
}

fn is_hidden(name: &str) -> bool {
    name.to_ascii_lowercase().contains(HIDDEN_MARK)
}

impl<'a> Grader<'a> {
    pub const fn new(executor: &'a dyn TestExecutor, scratch: &'a Path, seed: u64) -> Self {
        Self { executor, scratch, seed }
    }

    pub fn grade(
        &self,
        task: &Task,
        revision: Option<&str>,
        patch: Option<&[u8]>,
    ) -> Result<Graded, CoderError> {
        let source = Source::open(&task.repository, revision)?;
        let workspace = Workspace::create(self.scratch, &source, &CopyLimits::default())?;
        let tree = workspace.fresh_copy_of_base()?;
        if let Some(bytes) = patch {
            let limits = PatchLimits::default();
            let applied =
                parse_patch(bytes, &limits).map_err(|error| error.to_string()).and_then(|parsed| {
                    let options = ApplyOptions {
                        dry_run: false,
                        reverse: false,
                        max_offset: 0,
                        limits: limits.clone(),
                    };
                    apply_patch(&parsed, tree.root(), &options)
                        .map(|_| ())
                        .map_err(|error| error.to_string())
                });
            if let Err(reason) = applied {
                return Ok(Graded::unapplied(format!("the patch does not apply: {reason}")));
            }
        }
        copy_hidden(&task.hidden, tree.root())?;
        let found = plan(tree.root())?;
        let Some(command) = found.commands.first() else {
            return Ok(Graded::unapplied("no test command was discovered".to_owned()));
        };
        let run = self.executor.run(&tree, command, self.seed);
        let outcomes = run.outcomes();
        let mut graded = Graded {
            applied: true,
            status: run.status,
            hidden_total: 0,
            hidden_passed: 0,
            visible_passed: BTreeSet::new(),
            visible_failed: Vec::new(),
            reason: run.reason.clone(),
        };
        for (name, status) in outcomes {
            match (is_hidden(&name), status) {
                (true, TestStatus::Passed) => {
                    graded.hidden_total += 1;
                    graded.hidden_passed += 1;
                }
                (true, _) => graded.hidden_total += 1,
                (false, TestStatus::Passed) => {
                    graded.visible_passed.insert(name);
                }
                (false, TestStatus::Failed) => graded.visible_failed.push(name),
                (false, TestStatus::Skipped) => {}
            }
        }
        Ok(graded)
    }
}

fn copy_hidden(hidden: &Path, destination: &WorkspaceRoot) -> Result<(), CoderError> {
    let source = WorkspaceRoot::open(hidden)?;
    let walk = source.walk(None, WalkLimits { max_entries: 100, max_depth: 8 })?;
    for entry in &walk.entries {
        if entry.metadata.kind != EntryKind::File {
            continue;
        }
        let bytes = source.read_file(&entry.path, 1024 * 1024)?;
        destination.write_file(&entry.path, &bytes, false, WriteMode::Replace)?;
    }
    Ok(())
}
