use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;

use super::config::RepositoryConfig;
use super::error::GitError;
use super::id::{ObjectId, ObjectKind};
use super::limits::GitLimits;
use super::loose::RawObject;
use super::object::{Commit, Tag, TreeEntry, parse_tree};
use super::odb::Odb;
use super::refs::{Head, RefStore, Reference};
use crate::path::RelativePath;
use crate::root::{EntryKind, RootError, WorkspaceRoot};

const MAX_GITFILE_BYTES: u64 = 4096;
const MAX_SHALLOW_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PEEL_STEPS: usize = 16;
const GIT_DIRECTORY: &str = ".git";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RepositoryInfo {
    pub git_dir: String,
    pub work_tree: Option<String>,
    pub linked_worktree: bool,
    pub shallow: bool,
    pub uses_alternates: bool,
    pub packs: usize,
}

#[derive(Debug)]
pub struct Repository {
    pub(crate) work_tree: Option<WorkspaceRoot>,
    pub(crate) git_dir: WorkspaceRoot,
    pub(crate) odb: Odb,
    pub(crate) refs: RefStore,
    shallow: HashSet<ObjectId>,
    info: RepositoryInfo,
}

fn not_a_repository(path: &Path) -> GitError {
    GitError::NotARepository { path: path.display().to_string() }
}

fn open_directory(path: &Path) -> Result<WorkspaceRoot, GitError> {
    WorkspaceRoot::open(path).map_err(|error| match error {
        RootError::NotFound { .. } | RootError::NotDirectory { .. } => not_a_repository(path),
        RootError::Io { source, .. } if source.kind() == std::io::ErrorKind::NotFound => {
            not_a_repository(path)
        }
        other => GitError::Root(other),
    })
}

fn parse_pointer(bytes: &[u8], prefix: &str) -> Result<PathBuf, GitError> {
    let corrupt = || GitError::CorruptFile {
        file: GIT_DIRECTORY.to_owned(),
        reason: "not a pointer to a Git directory",
    };
    let text = std::str::from_utf8(bytes).map_err(|_| corrupt())?;
    let line = text.lines().next().unwrap_or_default();
    let target = line.strip_prefix(prefix).unwrap_or(line).trim();
    if target.is_empty() || target.contains('\0') {
        return Err(corrupt());
    }
    Ok(PathBuf::from(target))
}

fn is_directory(root: &WorkspaceRoot, components: &[&str]) -> Result<bool, GitError> {
    Ok(root.metadata_of(components)?.is_some_and(|metadata| metadata.kind == EntryKind::Directory))
}

fn looks_like_git_directory(root: &WorkspaceRoot) -> Result<bool, GitError> {
    let head =
        root.metadata_of(&["HEAD"])?.is_some_and(|metadata| metadata.kind == EntryKind::File);
    let objects = is_directory(root, &["objects"])?;
    let commondir = root.metadata_of(&["commondir"])?.is_some();
    Ok(head && (objects || commondir))
}

impl Repository {
    pub fn open(path: &Path) -> Result<Self, GitError> {
        Self::open_with(path, &GitLimits::default())
    }

    pub fn open_with(path: &Path, limits: &GitLimits) -> Result<Self, GitError> {
        let top = open_directory(path)?;
        match top.metadata_of(&[GIT_DIRECTORY])? {
            Some(metadata) if metadata.kind == EntryKind::Directory => {
                let git_dir = top.sub_root(&[GIT_DIRECTORY])?;
                Self::assemble(Some(top), git_dir, limits)
            }
            Some(metadata) if metadata.kind == EntryKind::File => {
                let bytes = top.read_file_of(&[GIT_DIRECTORY], MAX_GITFILE_BYTES)?;
                let target = parse_pointer(&bytes, "gitdir:")?;
                let resolved = if target.is_absolute() { target } else { top.path().join(target) };
                let git_dir = open_directory(&resolved)?;
                Self::assemble(Some(top), git_dir, limits)
            }
            None if looks_like_git_directory(&top)? => Self::assemble(None, top, limits),
            Some(_) | None => Err(not_a_repository(path)),
        }
    }

    fn assemble(
        work_tree: Option<WorkspaceRoot>,
        git_dir: WorkspaceRoot,
        limits: &GitLimits,
    ) -> Result<Self, GitError> {
        if !looks_like_git_directory(&git_dir)? {
            return Err(not_a_repository(git_dir.path()));
        }
        let (common_dir, linked_worktree) =
            match git_dir.read_file_of(&["commondir"], MAX_GITFILE_BYTES) {
                Ok(bytes) => {
                    let target = parse_pointer(&bytes, "")?;
                    let resolved =
                        if target.is_absolute() { target } else { git_dir.path().join(target) };
                    (open_directory(&resolved)?, true)
                }
                Err(RootError::NotFound { .. }) => (git_dir.try_clone()?, false),
                Err(error) => return Err(error.into()),
            };
        if !is_directory(&common_dir, &["objects"])? {
            return Err(not_a_repository(common_dir.path()));
        }
        check_config(&common_dir, limits)?;
        let shallow = read_shallow(&common_dir)?;
        let odb = Odb::open(common_dir.try_clone()?, limits)?;
        let refs = RefStore::new(git_dir.try_clone()?, common_dir.try_clone()?, limits);
        let info = RepositoryInfo {
            git_dir: git_dir.path().display().to_string(),
            work_tree: work_tree.as_ref().map(|root| root.path().display().to_string()),
            linked_worktree,
            shallow: !shallow.is_empty(),
            uses_alternates: odb.uses_alternates(),
            packs: odb.pack_count(),
        };
        Ok(Self { work_tree, git_dir, odb, refs, shallow, info })
    }

    pub fn info(&self) -> &RepositoryInfo {
        &self.info
    }

    pub fn limits(&self) -> &GitLimits {
        self.odb.limits()
    }

    pub fn is_shallow_boundary(&self, id: &ObjectId) -> bool {
        self.shallow.contains(id)
    }

    pub fn head(&self) -> Result<Head, GitError> {
        self.refs.head()
    }

    pub fn head_commit(&self) -> Result<Option<ObjectId>, GitError> {
        match self.refs.head()? {
            Head::Detached { target } => Ok(Some(target)),
            Head::Branch { target, .. } => Ok(target),
        }
    }

    pub fn references(&self, prefix: &str) -> Result<Vec<Reference>, GitError> {
        self.refs.list(prefix)
    }

    pub fn read_object(&self, id: &ObjectId) -> Result<Arc<RawObject>, GitError> {
        self.odb.read(id)
    }

    pub fn contains(&self, id: &ObjectId) -> Result<bool, GitError> {
        self.odb.contains(id)
    }

    pub fn commit(&self, id: &ObjectId) -> Result<Commit, GitError> {
        let object = self.odb.read_kind(id, ObjectKind::Commit)?;
        let mut commit = Commit::parse(*id, &object.data)?;
        if self.shallow.contains(id) {
            commit.parents.clear();
        }
        Ok(commit)
    }

    pub fn tree(&self, id: &ObjectId) -> Result<Vec<TreeEntry>, GitError> {
        let object = self.odb.read_kind(id, ObjectKind::Tree)?;
        parse_tree(*id, &object.data, self.limits().max_tree_entries)
    }

    pub fn blob(&self, id: &ObjectId, limit: u64) -> Result<Arc<RawObject>, GitError> {
        let object = self.odb.read_kind(id, ObjectKind::Blob)?;
        if object.data.len() as u64 > limit {
            return Err(GitError::ObjectTooLarge { id: *id, limit });
        }
        Ok(object)
    }

    pub fn peel_to_commit(&self, id: &ObjectId) -> Result<ObjectId, GitError> {
        let mut current = *id;
        for _ in 0..MAX_PEEL_STEPS {
            let object = self.odb.read(&current)?;
            match object.kind {
                ObjectKind::Commit => return Ok(current),
                ObjectKind::Tag => current = Tag::parse(current, &object.data)?.target,
                found @ (ObjectKind::Tree | ObjectKind::Blob) => {
                    return Err(GitError::WrongKind {
                        id: current,
                        expected: ObjectKind::Commit,
                        found,
                    });
                }
            }
        }
        Err(GitError::LimitExceeded { what: "tag nesting", limit: MAX_PEEL_STEPS as u64 })
    }

    pub fn peel_to_tree(&self, id: &ObjectId) -> Result<ObjectId, GitError> {
        let mut current = *id;
        for _ in 0..MAX_PEEL_STEPS {
            let object = self.odb.read(&current)?;
            match object.kind {
                ObjectKind::Tree => return Ok(current),
                ObjectKind::Commit => return Ok(Commit::parse(current, &object.data)?.tree),
                ObjectKind::Tag => current = Tag::parse(current, &object.data)?.target,
                found @ ObjectKind::Blob => {
                    return Err(GitError::WrongKind {
                        id: current,
                        expected: ObjectKind::Tree,
                        found,
                    });
                }
            }
        }
        Err(GitError::LimitExceeded { what: "tag nesting", limit: MAX_PEEL_STEPS as u64 })
    }

    pub fn entry_in_tree(
        &self,
        tree: &ObjectId,
        path: &RelativePath,
    ) -> Result<Option<TreeEntry>, GitError> {
        let mut current = *tree;
        let mut components = path.components().peekable();
        while let Some(component) = components.next() {
            let entries = self.tree(&current)?;
            let Some(entry) = entries.into_iter().find(|entry| entry.name == component.as_bytes())
            else {
                return Ok(None);
            };
            if components.peek().is_none() {
                return Ok(Some(entry));
            }
            if !entry.is_tree() {
                return Ok(None);
            }
            current = entry.id;
        }
        Ok(None)
    }

    pub fn entry_at(
        &self,
        commit: &ObjectId,
        path: &RelativePath,
    ) -> Result<Option<TreeEntry>, GitError> {
        let tree = self.commit(commit)?.tree;
        self.entry_in_tree(&tree, path)
    }

    pub fn read_file_at(
        &self,
        commit: &ObjectId,
        path: &RelativePath,
        limit: u64,
    ) -> Result<Option<Arc<RawObject>>, GitError> {
        match self.entry_at(commit, path)? {
            Some(entry) if !entry.is_tree() => Ok(Some(self.blob(&entry.id, limit)?)),
            _ => Ok(None),
        }
    }

    pub(crate) fn expand_prefix(&self, prefix: &str) -> Result<ObjectId, GitError> {
        self.odb.expand(prefix)
    }
}

fn check_config(common_dir: &WorkspaceRoot, limits: &GitLimits) -> Result<(), GitError> {
    let bytes = match common_dir.read_file_of(&["config"], limits.max_config_bytes) {
        Ok(bytes) => bytes,
        Err(RootError::NotFound { .. }) => return Ok(()),
        Err(RootError::TooLarge { .. }) => {
            return Err(GitError::LimitExceeded {
                what: "repository configuration size",
                limit: limits.max_config_bytes,
            });
        }
        Err(error) => return Err(error.into()),
    };
    let config = RepositoryConfig::parse(&String::from_utf8_lossy(&bytes));
    if config.format_version > 1 {
        return Err(GitError::Unsupported { feature: "a repository format newer than version 1" });
    }
    if config.object_format.as_deref().is_some_and(|format| format != "sha1") {
        return Err(GitError::Unsupported { feature: "an object format other than SHA-1" });
    }
    if config.ref_storage.as_deref().is_some_and(|storage| storage != "files") {
        return Err(GitError::Unsupported { feature: "a reference storage other than files" });
    }
    Ok(())
}

fn read_shallow(common_dir: &WorkspaceRoot) -> Result<HashSet<ObjectId>, GitError> {
    let bytes = match common_dir.read_file_of(&["shallow"], MAX_SHALLOW_BYTES) {
        Ok(bytes) => bytes,
        Err(RootError::NotFound { .. }) => return Ok(HashSet::new()),
        Err(RootError::TooLarge { .. }) => {
            return Err(GitError::LimitExceeded {
                what: "shallow file size",
                limit: MAX_SHALLOW_BYTES,
            });
        }
        Err(error) => return Err(error.into()),
    };
    let text = String::from_utf8_lossy(&bytes);
    Ok(text.lines().filter_map(|line| ObjectId::from_hex(line.trim())).collect())
}
