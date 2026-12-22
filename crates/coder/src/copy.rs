use serde::Serialize;
use sysora_code::{EntryKind, RelativePath, WalkLimits, WorkspaceRoot, WriteMode};

use crate::error::CoderError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyLimits {
    pub max_files: usize,
    pub max_file_bytes: u64,
    pub max_total_bytes: u64,
}

impl Default for CopyLimits {
    fn default() -> Self {
        Self {
            max_files: 100_000,
            max_file_bytes: 32 * 1024 * 1024,
            max_total_bytes: 512 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct CopyReport {
    pub files: usize,
    pub bytes: u64,
    pub symlinks: usize,
    pub skipped_links: Vec<String>,
    pub skipped_special: usize,
    pub submodules: Vec<String>,
}

pub fn link_stays_inside(link: &RelativePath, target: &str) -> bool {
    if target.is_empty() || target.starts_with('/') || target.contains(['\0', '\\']) {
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
                if RelativePath::parse(name).is_err() {
                    return false;
                }
                depth += 1;
            }
        }
    }
    true
}

pub fn copy_tree(
    source: &WorkspaceRoot,
    destination: &WorkspaceRoot,
    skip: &dyn Fn(&str) -> bool,
    limits: &CopyLimits,
) -> Result<CopyReport, CoderError> {
    if !destination.list_names(&[], 1)?.is_empty() {
        return Err(CoderError::Workspace("the destination directory is not empty".to_owned()));
    }
    let walk = source.walk_skipping(
        None,
        WalkLimits { max_entries: limits.max_files.saturating_mul(2).max(16), max_depth: 64 },
        skip,
    )?;
    if walk.truncated {
        return Err(CoderError::LimitExceeded {
            what: "entries in the tree",
            limit: limits.max_files as u64,
        });
    }
    let mut report = CopyReport::default();
    for entry in walk.entries {
        match entry.metadata.kind {
            EntryKind::Directory => destination.create_dir_all(&entry.path)?,
            EntryKind::File => {
                if report.files >= limits.max_files {
                    return Err(CoderError::LimitExceeded {
                        what: "files in the tree",
                        limit: limits.max_files as u64,
                    });
                }
                if entry.metadata.size > limits.max_file_bytes {
                    return Err(CoderError::LimitExceeded {
                        what: "bytes in a file",
                        limit: limits.max_file_bytes,
                    });
                }
                report.bytes = report.bytes.saturating_add(entry.metadata.size);
                if report.bytes > limits.max_total_bytes {
                    return Err(CoderError::LimitExceeded {
                        what: "bytes in the tree",
                        limit: limits.max_total_bytes,
                    });
                }
                let content = source.read_file(&entry.path, limits.max_file_bytes)?;
                destination.write_file(
                    &entry.path,
                    &content,
                    entry.metadata.is_executable(),
                    WriteMode::CreateNew,
                )?;
                report.files += 1;
            }
            EntryKind::Symlink => {
                let target = source.read_link(&entry.path)?;
                if link_stays_inside(&entry.path, &target) {
                    destination.symlink(&entry.path, &target)?;
                    report.symlinks += 1;
                } else {
                    report.skipped_links.push(entry.path.to_string());
                }
            }
            EntryKind::Other => report.skipped_special += 1,
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use sysora_code::{RelativePath, WorkspaceRoot, WriteMode};

    use super::{CopyLimits, copy_tree, link_stays_inside};

    fn rel(text: &str) -> RelativePath {
        RelativePath::parse(text).unwrap()
    }

    #[test]
    fn links_must_stay_inside_the_tree() {
        let link = rel("a/b/link");
        assert!(link_stays_inside(&link, "../c"));
        assert!(link_stays_inside(&link, "sibling"));
        assert!(!link_stays_inside(&link, "../../../x"));
        assert!(!link_stays_inside(&link, "/etc/passwd"));
        assert!(!link_stays_inside(&link, ""));
        assert!(!link_stays_inside(&link, "a\\b"));
        assert!(!link_stays_inside(&link, "x/.git/y"));
        assert!(!link_stays_inside(&rel("top"), "../outside"));
    }

    #[test]
    fn a_copy_keeps_content_modes_and_inside_links_and_drops_the_rest() {
        let from = tempfile::tempdir().unwrap();
        let to = tempfile::tempdir().unwrap();
        let source = WorkspaceRoot::open(from.path()).unwrap();
        source.write_file(&rel("src/lib.rs"), b"fn a() {}\n", false, WriteMode::CreateNew).unwrap();
        source.write_file(&rel("run.sh"), b"x", true, WriteMode::CreateNew).unwrap();
        std::fs::create_dir_all(from.path().join(".git")).unwrap();
        std::fs::write(from.path().join(".git/config"), b"x").unwrap();
        source.symlink(&rel("inside"), "src/lib.rs").unwrap();
        source.symlink(&rel("outside"), "/etc/passwd").unwrap();
        source.create_dir_all(&rel("empty/dir")).unwrap();
        let destination = WorkspaceRoot::open(to.path()).unwrap();
        let report = copy_tree(&source, &destination, &|_| false, &CopyLimits::default()).unwrap();
        assert_eq!(report.files, 2);
        assert_eq!(report.symlinks, 1);
        assert_eq!(report.skipped_links, vec!["outside".to_owned()]);
        assert_eq!(destination.read_file(&rel("src/lib.rs"), 100).unwrap(), b"fn a() {}\n");
        assert!(destination.metadata(&rel("run.sh")).unwrap().unwrap().is_executable());
        assert!(!to.path().join(".git").exists());
        assert_eq!(destination.read_link(&rel("inside")).unwrap(), "src/lib.rs");
        assert!(destination.metadata(&rel("outside")).unwrap().is_none());
        assert!(destination.metadata(&rel("empty/dir")).unwrap().is_some());
    }

    #[test]
    fn a_copy_refuses_a_destination_that_is_not_empty_and_enforces_limits() {
        let from = tempfile::tempdir().unwrap();
        let to = tempfile::tempdir().unwrap();
        let source = WorkspaceRoot::open(from.path()).unwrap();
        source.write_file(&rel("a"), b"12345", false, WriteMode::CreateNew).unwrap();
        source.write_file(&rel("b"), b"12345", false, WriteMode::CreateNew).unwrap();
        let destination = WorkspaceRoot::open(to.path()).unwrap();
        let small = CopyLimits { max_total_bytes: 7, ..CopyLimits::default() };
        assert!(copy_tree(&source, &destination, &|_| false, &small).is_err());
        let few = CopyLimits { max_files: 1, ..CopyLimits::default() };
        let again = tempfile::tempdir().unwrap();
        let second = WorkspaceRoot::open(again.path()).unwrap();
        assert!(copy_tree(&source, &second, &|_| false, &few).is_err());
        let third = tempfile::tempdir().unwrap();
        let busy = WorkspaceRoot::open(third.path()).unwrap();
        busy.write_file(&rel("x"), b"1", false, WriteMode::CreateNew).unwrap();
        assert!(copy_tree(&source, &busy, &|_| false, &CopyLimits::default()).is_err());
    }
}
