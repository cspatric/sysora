use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};

use sysora_code::WorkspaceRoot;

use crate::copy::{CopyLimits, CopyReport, copy_tree};
use crate::error::CoderError;
use crate::fingerprint::{TreeDigest, digest_tree};
use crate::source::Source;

const BASE: &str = "base";
const TREE: &str = "tree";
const RUNS: &str = "runs";

#[derive(Debug)]
pub struct Workspace {
    directory: Mutex<Option<tempfile::TempDir>>,
    path: PathBuf,
    base: WorkspaceRoot,
    tree: WorkspaceRoot,
    counter: AtomicU32,
    limits: CopyLimits,
    base_digest: TreeDigest,
    copied: CopyReport,
}

#[derive(Debug)]
pub struct RunTree {
    root: WorkspaceRoot,
    path: PathBuf,
    removed: bool,
}

impl RunTree {
    pub fn root(&self) -> &WorkspaceRoot {
        &self.root
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn remove(&mut self) -> bool {
        if self.removed {
            return true;
        }
        self.removed = std::fs::remove_dir_all(&self.path).is_ok();
        self.removed
    }
}

impl Drop for RunTree {
    fn drop(&mut self) {
        self.remove();
    }
}

fn is_inside(path: &Path, parent: &Path) -> bool {
    path.starts_with(parent)
}

fn outside_source(parent: &Path, source: &Source) -> Result<(), CoderError> {
    let canonical_parent = parent
        .canonicalize()
        .map_err(|error| CoderError::io("the workspace root cannot be resolved", &error))?;
    let canonical_source = source
        .path()
        .canonicalize()
        .map_err(|error| CoderError::io("the repository cannot be resolved", &error))?;
    if is_inside(&canonical_parent, &canonical_source)
        || is_inside(&canonical_source, &canonical_parent)
    {
        return Err(CoderError::Workspace(
            "the workspace root must be a directory that neither holds nor lies inside the repository"
                .to_owned(),
        ));
    }
    Ok(())
}

impl Workspace {
    pub fn create(parent: &Path, source: &Source, limits: &CopyLimits) -> Result<Self, CoderError> {
        std::fs::create_dir_all(parent)
            .map_err(|error| CoderError::io("the workspace root cannot be created", &error))?;
        outside_source(parent, source)?;
        let directory = tempfile::Builder::new()
            .prefix("sysora-fix-")
            .tempdir_in(parent)
            .map_err(|error| CoderError::io("the workspace cannot be created", &error))?;
        let path = directory.path().to_path_buf();
        std::fs::create_dir(path.join(RUNS))
            .map_err(|error| CoderError::io("the runs directory cannot be created", &error))?;
        let base = WorkspaceRoot::create(&path.join(BASE))?;
        let copied = source.materialize(&base, limits)?;
        let base_digest = digest_tree(&base, &|_| false, limits)?;
        let tree = WorkspaceRoot::create(&path.join(TREE))?;
        copy_tree(&base, &tree, &|_| false, limits)?;
        Ok(Self {
            directory: Mutex::new(Some(directory)),
            path,
            base,
            tree,
            counter: AtomicU32::new(0),
            limits: limits.clone(),
            base_digest,
            copied,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn tree(&self) -> &WorkspaceRoot {
        &self.tree
    }

    pub fn base_root(&self) -> &WorkspaceRoot {
        &self.base
    }

    pub fn tree_path(&self) -> PathBuf {
        self.path.join(TREE)
    }

    pub fn limits(&self) -> &CopyLimits {
        &self.limits
    }

    pub fn base_digest(&self) -> &TreeDigest {
        &self.base_digest
    }

    pub fn base_is_untouched(&self) -> Result<bool, CoderError> {
        Ok(digest_tree(&self.base, &|_| false, &self.limits)? == self.base_digest)
    }

    pub fn copy_report(&self) -> &CopyReport {
        &self.copied
    }

    pub fn current_digest(&self) -> Result<TreeDigest, CoderError> {
        digest_tree(&self.tree, &|_| false, &self.limits)
    }

    pub fn keep(&self) -> PathBuf {
        let held = self.directory.lock().unwrap_or_else(PoisonError::into_inner).take();
        match held {
            Some(directory) => directory.keep(),
            None => self.path.clone(),
        }
    }

    fn next_run(&self) -> Result<(WorkspaceRoot, PathBuf), CoderError> {
        let number = self.counter.fetch_add(1, Ordering::SeqCst);
        let path = self.path.join(RUNS).join(format!("run-{number}"));
        let root = WorkspaceRoot::create(&path)?;
        Ok((root, path))
    }

    pub fn fresh_copy_of_edits(&self) -> Result<RunTree, CoderError> {
        let (root, path) = self.next_run()?;
        let run = RunTree { root, path, removed: false };
        copy_tree(&self.tree, run.root(), &|_| false, &self.limits)?;
        Ok(run)
    }

    pub fn fresh_copy_of_base(&self) -> Result<RunTree, CoderError> {
        let (root, path) = self.next_run()?;
        let run = RunTree { root, path, removed: false };
        copy_tree(&self.base, run.root(), &|_| false, &self.limits)?;
        Ok(run)
    }
}

#[cfg(test)]
mod tests {
    use sysora_code::{RelativePath, WriteMode};

    use super::Workspace;
    use crate::copy::CopyLimits;
    use crate::source::Source;

    fn rel(text: &str) -> RelativePath {
        RelativePath::parse(text).unwrap()
    }

    fn plain_repository(directory: &std::path::Path) {
        std::fs::create_dir_all(directory.join("src")).unwrap();
        std::fs::write(directory.join("src/lib.txt"), b"one\n").unwrap();
        std::fs::write(directory.join("README"), b"readme\n").unwrap();
    }

    #[test]
    fn a_workspace_is_a_copy_and_edits_never_reach_the_original() {
        let original = tempfile::tempdir().unwrap();
        plain_repository(original.path());
        let parent = tempfile::tempdir().unwrap();
        let source = Source::open(original.path(), None).unwrap();
        let workspace = Workspace::create(parent.path(), &source, &CopyLimits::default()).unwrap();
        assert_eq!(workspace.copy_report().files, 2);
        workspace
            .tree()
            .write_file(&rel("src/lib.txt"), b"two\n", false, WriteMode::Replace)
            .unwrap();
        assert_eq!(std::fs::read(original.path().join("src/lib.txt")).unwrap(), b"one\n");
        assert_ne!(workspace.current_digest().unwrap(), *workspace.base_digest());
        assert!(workspace.base_is_untouched().unwrap());
        assert!(workspace.path().starts_with(parent.path()));
    }

    #[test]
    fn a_workspace_root_inside_or_around_the_repository_is_refused() {
        let original = tempfile::tempdir().unwrap();
        plain_repository(original.path());
        let source = Source::open(original.path(), None).unwrap();
        let inside = original.path().join("work");
        assert!(Workspace::create(&inside, &source, &CopyLimits::default()).is_err());
        let around = original.path().parent().unwrap();
        assert!(Workspace::create(around, &source, &CopyLimits::default()).is_err());
    }

    #[test]
    fn run_copies_are_disjoint_and_removed_when_dropped() {
        let original = tempfile::tempdir().unwrap();
        plain_repository(original.path());
        let parent = tempfile::tempdir().unwrap();
        let source = Source::open(original.path(), None).unwrap();
        let workspace = Workspace::create(parent.path(), &source, &CopyLimits::default()).unwrap();
        workspace
            .tree()
            .write_file(&rel("src/lib.txt"), b"edited\n", false, WriteMode::Replace)
            .unwrap();
        let edited = workspace.fresh_copy_of_edits().unwrap();
        let base = workspace.fresh_copy_of_base().unwrap();
        assert_eq!(edited.root().read_file(&rel("src/lib.txt"), 100).unwrap(), b"edited\n");
        assert_eq!(base.root().read_file(&rel("src/lib.txt"), 100).unwrap(), b"one\n");
        edited.root().write_file(&rel("junk"), b"x", false, WriteMode::CreateNew).unwrap();
        assert!(workspace.tree().metadata(&rel("junk")).unwrap().is_none());
        let path = edited.path().to_path_buf();
        drop(edited);
        assert!(!path.exists());
    }

    #[test]
    fn keeping_a_workspace_leaves_it_on_disk() {
        let original = tempfile::tempdir().unwrap();
        plain_repository(original.path());
        let parent = tempfile::tempdir().unwrap();
        let source = Source::open(original.path(), None).unwrap();
        let workspace = Workspace::create(parent.path(), &source, &CopyLimits::default()).unwrap();
        let path = workspace.keep();
        drop(workspace);
        assert!(path.join("tree/README").exists());
        assert!(path.join("base/README").exists());
    }
}
