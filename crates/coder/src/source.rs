use std::path::{Path, PathBuf};

use serde::Serialize;
use sysora_code::{GitError, MaterializeOptions, ObjectId, Repository, RootError, WorkspaceRoot};

use crate::copy::{CopyLimits, CopyReport, copy_tree};
use crate::error::CoderError;
use crate::fingerprint::{TreeDigest, digest_tree};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Git,
    Directory,
}

#[derive(Debug)]
pub struct Source {
    path: PathBuf,
    kind: SourceKind,
    repository: Option<Repository>,
    commit: Option<ObjectId>,
    tree: Option<ObjectId>,
    directory: Option<WorkspaceRoot>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SourceSummary {
    pub kind: SourceKind,
    pub base: String,
    pub revision: Option<String>,
}

impl Source {
    pub fn open(path: &Path, revision: Option<&str>) -> Result<Self, CoderError> {
        match Repository::open(path) {
            Ok(repository) => {
                let spec = revision.unwrap_or("HEAD");
                let commit = repository.resolve_commit(spec)?;
                let tree = repository.commit(&commit)?.tree;
                Ok(Self {
                    path: path.to_path_buf(),
                    kind: SourceKind::Git,
                    repository: Some(repository),
                    commit: Some(commit),
                    tree: Some(tree),
                    directory: None,
                })
            }
            Err(GitError::NotARepository { .. }) => {
                if revision.is_some() {
                    return Err(CoderError::Source(
                        "a revision was given but the path is not a Git repository".to_owned(),
                    ));
                }
                let directory = WorkspaceRoot::open(path).map_err(|error| match error {
                    RootError::NotFound { .. } | RootError::NotDirectory { .. } => {
                        CoderError::Source("the repository path is not a directory".to_owned())
                    }
                    other => CoderError::from(other),
                })?;
                Ok(Self {
                    path: path.to_path_buf(),
                    kind: SourceKind::Directory,
                    repository: None,
                    commit: None,
                    tree: None,
                    directory: Some(directory),
                })
            }
            Err(other) => Err(other.into()),
        }
    }

    pub fn kind(&self) -> SourceKind {
        self.kind
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn repository(&self) -> Option<&Repository> {
        self.repository.as_ref()
    }

    pub fn commit(&self) -> Option<&ObjectId> {
        self.commit.as_ref()
    }

    pub fn tree(&self) -> Option<&ObjectId> {
        self.tree.as_ref()
    }

    pub fn fingerprint(&self, limits: &CopyLimits) -> Result<Option<TreeDigest>, CoderError> {
        match &self.directory {
            Some(root) => Ok(Some(digest_tree(root, &|_| false, limits)?)),
            None => Ok(None),
        }
    }

    pub fn summary(&self, revision: Option<&str>) -> SourceSummary {
        SourceSummary {
            kind: self.kind,
            base: self.commit.map_or_else(|| "directory".to_owned(), |commit| commit.to_hex()),
            revision: revision.map(str::to_owned),
        }
    }

    pub fn materialize(
        &self,
        destination: &WorkspaceRoot,
        limits: &CopyLimits,
    ) -> Result<CopyReport, CoderError> {
        if let (Some(repository), Some(tree)) = (&self.repository, &self.tree) {
            let options = MaterializeOptions {
                max_files: limits.max_files,
                max_file_bytes: limits.max_file_bytes,
                max_total_bytes: limits.max_total_bytes,
            };
            let report = repository.materialize(tree, destination, &options)?;
            return Ok(CopyReport {
                files: report.files,
                bytes: report.bytes,
                symlinks: report.symlinks,
                skipped_links: report.skipped_symlinks.iter().map(ToString::to_string).collect(),
                skipped_special: report.skipped_names,
                submodules: report.submodules.iter().map(ToString::to_string).collect(),
            });
        }
        match &self.directory {
            Some(root) => copy_tree(root, destination, &|name| name == ".git", limits),
            None => {
                Err(CoderError::Source("the source holds neither a tree nor a directory".into()))
            }
        }
    }
}
