use serde::Serialize;
use thiserror::Error;

use crate::git::{EntryType, GitError, ObjectId, Repository};
use crate::path::RelativePath;
use crate::root::{RootError, WorkspaceRoot, WriteMode};

#[derive(Debug, Error)]
pub enum WorkspaceError {
    #[error("the destination directory is not empty")]
    NotEmpty,
    #[error("{what} exceeds the limit of {limit}")]
    LimitExceeded { what: &'static str, limit: u64 },
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    Root(#[from] RootError),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterializeOptions {
    pub max_files: usize,
    pub max_file_bytes: u64,
    pub max_total_bytes: u64,
}

impl Default for MaterializeOptions {
    fn default() -> Self {
        Self {
            max_files: 100_000,
            max_file_bytes: 32 * 1024 * 1024,
            max_total_bytes: 512 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct MaterializeReport {
    pub files: usize,
    pub bytes: u64,
    pub symlinks: usize,
    pub skipped_symlinks: Vec<RelativePath>,
    pub submodules: Vec<RelativePath>,
    pub skipped_names: usize,
}

fn stays_inside(link: &RelativePath, target: &str) -> bool {
    if target.is_empty()
        || target.starts_with('/')
        || target.contains('\0')
        || target.contains('\\')
    {
        return false;
    }
    let mut depth = link.depth().saturating_sub(1);
    for component in target.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
            }
            name => {
                if crate::path::validate_component(name).is_err() {
                    return false;
                }
                depth += 1;
            }
        }
    }
    true
}

impl Repository {
    pub fn materialize(
        &self,
        tree: &ObjectId,
        destination: &WorkspaceRoot,
        options: &MaterializeOptions,
    ) -> Result<MaterializeReport, WorkspaceError> {
        if !destination.list_names(&[], 1)?.is_empty() {
            return Err(WorkspaceError::NotEmpty);
        }
        let listing = self.list_tree(tree, None, options.max_files)?;
        if listing.truncated {
            return Err(WorkspaceError::LimitExceeded {
                what: "files in the tree",
                limit: options.max_files as u64,
            });
        }
        let mut report = MaterializeReport {
            skipped_names: listing.skipped_names,
            ..MaterializeReport::default()
        };
        for file in listing.files {
            match file.entry_type() {
                EntryType::File { executable } => {
                    let object = match self.blob(&file.id, options.max_file_bytes) {
                        Ok(object) => object,
                        Err(GitError::ObjectTooLarge { .. }) => {
                            return Err(WorkspaceError::LimitExceeded {
                                what: "bytes in a file",
                                limit: options.max_file_bytes,
                            });
                        }
                        Err(error) => return Err(error.into()),
                    };
                    report.bytes += object.data.len() as u64;
                    if report.bytes > options.max_total_bytes {
                        return Err(WorkspaceError::LimitExceeded {
                            what: "bytes in the workspace",
                            limit: options.max_total_bytes,
                        });
                    }
                    destination.write_file(
                        &file.path,
                        &object.data,
                        executable,
                        WriteMode::CreateNew,
                    )?;
                    report.files += 1;
                }
                EntryType::Symlink => {
                    let object = self.blob(&file.id, 4096)?;
                    let target = String::from_utf8_lossy(&object.data).into_owned();
                    if stays_inside(&file.path, &target) {
                        destination.symlink(&file.path, &target)?;
                        report.symlinks += 1;
                    } else {
                        report.skipped_symlinks.push(file.path);
                    }
                }
                EntryType::Gitlink => {
                    destination.create_dir_all(&file.path)?;
                    report.submodules.push(file.path);
                }
                EntryType::Tree | EntryType::Unknown => report.skipped_names += 1,
            }
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::{MaterializeOptions, WorkspaceError, stays_inside};
    use crate::git::testkit::{FILE_MODE, Fixture};
    use crate::patch::{ApplyOptions, PatchLimits, apply_patch, diff_workspace, parse_patch};
    use crate::path::RelativePath;
    use crate::root::{WorkspaceRoot, WriteMode};

    fn rel(text: &str) -> RelativePath {
        RelativePath::parse(text).unwrap()
    }

    fn base_commit(fixture: &Fixture) -> crate::git::ObjectId {
        let tree = fixture.tree_from(&[
            ("src/main.rs", b"fn main() {}\n".as_slice(), FILE_MODE),
            ("src/lib.rs", b"pub fn a() {}\n", FILE_MODE),
            ("run.sh", b"#!/bin/sh\n", 0o100_755),
            ("docs/inside-link", b"../src/main.rs", 0o120_000),
            ("docs/outside-link", b"../../../etc/passwd", 0o120_000),
            ("vendor/sub", b"0123456789012345678901234567890123456789", 0o160_000),
            (".git/config", b"[core]\n", FILE_MODE),
        ]);
        fixture.commit_tree(tree, &[], "Alice", 1, "base")
    }

    #[test]
    fn a_tree_is_materialized_without_git_data_and_without_escaping_links() {
        let fixture = Fixture::new();
        let commit = base_commit(&fixture);
        let repository = fixture.open();
        let tree = repository.commit(&commit).unwrap().tree;
        let directory = tempfile::tempdir().unwrap();
        let root = WorkspaceRoot::open(directory.path()).unwrap();
        let report = repository.materialize(&tree, &root, &MaterializeOptions::default()).unwrap();
        assert_eq!(report.files, 3);
        assert_eq!(report.symlinks, 1);
        assert_eq!(report.skipped_symlinks, vec![rel("docs/outside-link")]);
        assert_eq!(report.submodules, vec![rel("vendor/sub")]);
        assert_eq!(report.skipped_names, 1);
        assert!(!directory.path().join(".git").exists());
        assert!(directory.path().join("vendor/sub").is_dir());
        assert_eq!(
            std::fs::read_link(directory.path().join("docs/inside-link")).unwrap().to_str(),
            Some("../src/main.rs")
        );
        assert!(root.metadata(&rel("run.sh")).unwrap().unwrap().is_executable());
        let again = repository.materialize(&tree, &root, &MaterializeOptions::default());
        assert!(matches!(again, Err(WorkspaceError::NotEmpty)));
    }

    #[test]
    fn materialization_is_bounded() {
        let fixture = Fixture::new();
        let commit = base_commit(&fixture);
        let repository = fixture.open();
        let tree = repository.commit(&commit).unwrap().tree;
        for options in [
            MaterializeOptions { max_files: 2, ..MaterializeOptions::default() },
            MaterializeOptions { max_file_bytes: 5, ..MaterializeOptions::default() },
            MaterializeOptions { max_total_bytes: 20, ..MaterializeOptions::default() },
        ] {
            let directory = tempfile::tempdir().unwrap();
            let root = WorkspaceRoot::open(directory.path()).unwrap();
            assert!(matches!(
                repository.materialize(&tree, &root, &options),
                Err(WorkspaceError::LimitExceeded { .. })
            ));
        }
    }

    #[test]
    fn edits_in_a_workspace_become_a_patch_that_reproduces_them() {
        let fixture = Fixture::new();
        let commit = base_commit(&fixture);
        let repository = fixture.open();
        let tree = repository.commit(&commit).unwrap().tree;
        let first = tempfile::tempdir().unwrap();
        let edited = WorkspaceRoot::open(first.path()).unwrap();
        repository.materialize(&tree, &edited, &MaterializeOptions::default()).unwrap();
        edited
            .write_file(
                &rel("src/main.rs"),
                b"fn main() {\n    run();\n}\n",
                false,
                WriteMode::Replace,
            )
            .unwrap();
        edited
            .write_file(&rel("src/new/mod.rs"), b"// new\n", false, WriteMode::CreateNew)
            .unwrap();
        edited.remove_file(&rel("src/lib.rs")).unwrap();
        edited.write_file(&rel("run.sh"), b"#!/bin/sh\n", false, WriteMode::Replace).unwrap();
        let text = diff_workspace(&repository, &tree, &edited, 3, &PatchLimits::default()).unwrap();
        let patch = parse_patch(&text, &PatchLimits::default()).unwrap();
        assert_eq!(patch.files.len(), 4);
        let second = tempfile::tempdir().unwrap();
        let fresh = WorkspaceRoot::open(second.path()).unwrap();
        repository.materialize(&tree, &fresh, &MaterializeOptions::default()).unwrap();
        apply_patch(&patch, &fresh, &ApplyOptions::default()).unwrap();
        for path in ["src/main.rs", "src/new/mod.rs"] {
            assert_eq!(
                fresh.read_file(&rel(path), 1 << 20).unwrap(),
                edited.read_file(&rel(path), 1 << 20).unwrap()
            );
        }
        assert!(fresh.metadata(&rel("src/lib.rs")).unwrap().is_none());
        assert!(!fresh.metadata(&rel("run.sh")).unwrap().unwrap().is_executable());
        let unchanged =
            diff_workspace(&repository, &tree, &fresh, 3, &PatchLimits::default()).unwrap();
        assert_ne!(unchanged.len(), 0);
        let untouched_dir = tempfile::tempdir().unwrap();
        let untouched = WorkspaceRoot::open(untouched_dir.path()).unwrap();
        repository.materialize(&tree, &untouched, &MaterializeOptions::default()).unwrap();
        let nothing =
            diff_workspace(&repository, &tree, &untouched, 3, &PatchLimits::default()).unwrap();
        assert_eq!(nothing.len(), 0);
    }

    #[test]
    fn a_new_link_in_a_workspace_cannot_be_expressed_as_a_patch() {
        let fixture = Fixture::new();
        let commit = base_commit(&fixture);
        let repository = fixture.open();
        let tree = repository.commit(&commit).unwrap().tree;
        let directory = tempfile::tempdir().unwrap();
        let root = WorkspaceRoot::open(directory.path()).unwrap();
        repository.materialize(&tree, &root, &MaterializeOptions::default()).unwrap();
        root.symlink(&rel("sneaky"), "/etc/passwd").unwrap();
        let result = diff_workspace(&repository, &tree, &root, 3, &PatchLimits::default());
        assert!(matches!(result, Err(crate::patch::PatchError::Unsupported { .. })));
    }

    #[test]
    fn links_must_stay_inside_the_workspace() {
        let link = RelativePath::parse("a/b/link").unwrap();
        assert!(stays_inside(&link, "target.txt"));
        assert!(stays_inside(&link, "../sibling"));
        assert!(stays_inside(&link, "../../top"));
        assert!(!stays_inside(&link, "../../../escape"));
        assert!(!stays_inside(&link, "/etc/passwd"));
        assert!(!stays_inside(&link, ""));
        assert!(!stays_inside(&link, "x/../../../../y"));
        assert!(!stays_inside(&link, "a\\b"));
        assert!(!stays_inside(&link, ".git/config"));
        assert!(!stays_inside(&link, "ok/.GIT/x"));
        let top = RelativePath::parse("link").unwrap();
        assert!(!stays_inside(&top, "../x"));
        assert!(stays_inside(&top, "dir/../file"));
    }
}
