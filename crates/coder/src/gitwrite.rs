use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::ZlibEncoder;
use sysora_code::{EntryKind, ObjectId, ObjectKind, WalkLimits, WorkspaceRoot};

use crate::copy::CopyLimits;
use crate::error::CoderError;

const DIRECTORY_MODE: &str = "40000";
const FILE_MODE: &str = "100644";
const EXECUTABLE_MODE: &str = "100755";
const LINK_MODE: &str = "120000";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub name: String,
    pub email: String,
}

impl Identity {
    pub fn placeholder() -> Self {
        Self { name: "Sysora Coder".to_owned(), email: "coder@sysora.invalid".to_owned() }
    }
}

#[derive(Debug)]
pub struct GitStore {
    git_dir: PathBuf,
}

enum Node {
    Directory(BTreeMap<String, Node>),
    Entry { mode: &'static str, id: ObjectId },
}

fn io_error(context: &str, error: &std::io::Error) -> CoderError {
    CoderError::io(context, error)
}

fn clean_line(text: &str) -> String {
    text.chars().filter(|character| !matches!(character, '\n' | '\r' | '<' | '>' | '\0')).collect()
}

impl GitStore {
    pub fn init(repository: &Path, branch: &str) -> Result<Self, CoderError> {
        let git_dir = repository.join(".git");
        if git_dir.exists() {
            return Err(CoderError::Workspace(
                "the directory already holds a repository".to_owned(),
            ));
        }
        for sub in ["objects", "refs/heads", "refs/tags"] {
            std::fs::create_dir_all(git_dir.join(sub))
                .map_err(|error| io_error("the repository cannot be created", &error))?;
        }
        std::fs::write(git_dir.join("HEAD"), format!("ref: refs/heads/{branch}\n"))
            .map_err(|error| io_error("the repository cannot be created", &error))?;
        std::fs::write(git_dir.join("config"), "[core]\n\trepositoryformatversion = 0\n")
            .map_err(|error| io_error("the repository cannot be created", &error))?;
        Ok(Self { git_dir })
    }

    pub fn write_object(&self, kind: ObjectKind, data: &[u8]) -> Result<ObjectId, CoderError> {
        let id = ObjectId::hash_object(kind, data);
        let hex = id.to_hex();
        let directory = self.git_dir.join("objects").join(&hex[..2]);
        let file = directory.join(&hex[2..]);
        if file.exists() {
            return Ok(id);
        }
        std::fs::create_dir_all(&directory)
            .map_err(|error| io_error("an object cannot be written", &error))?;
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        let header = format!("{kind} {}\0", data.len());
        encoder
            .write_all(header.as_bytes())
            .and_then(|()| encoder.write_all(data))
            .map_err(|error| io_error("an object cannot be compressed", &error))?;
        let packed =
            encoder.finish().map_err(|error| io_error("an object cannot be compressed", &error))?;
        std::fs::write(&file, packed)
            .map_err(|error| io_error("an object cannot be written", &error))?;
        Ok(id)
    }

    fn write_tree(&self, entries: &BTreeMap<String, Node>) -> Result<ObjectId, CoderError> {
        let mut rows: Vec<(Vec<u8>, &'static str, String, ObjectId)> = Vec::new();
        for (name, node) in entries {
            let (mode, id, sort_name) = match node {
                Node::Directory(children) => {
                    (DIRECTORY_MODE, self.write_tree(children)?, format!("{name}/"))
                }
                Node::Entry { mode, id } => (*mode, *id, name.clone()),
            };
            rows.push((sort_name.into_bytes(), mode, name.clone(), id));
        }
        rows.sort_by(|left, right| left.0.cmp(&right.0));
        let mut data = Vec::new();
        for (_, mode, name, id) in rows {
            data.extend_from_slice(mode.as_bytes());
            data.push(b' ');
            data.extend_from_slice(name.as_bytes());
            data.push(0);
            data.extend_from_slice(id.as_bytes());
        }
        self.write_object(ObjectKind::Tree, &data)
    }

    pub fn snapshot(
        &self,
        root: &WorkspaceRoot,
        limits: &CopyLimits,
    ) -> Result<ObjectId, CoderError> {
        let walk = root.walk_skipping(
            None,
            WalkLimits { max_entries: limits.max_files.saturating_mul(2), max_depth: 64 },
            &|name| name == ".git",
        )?;
        if walk.truncated {
            return Err(CoderError::LimitExceeded {
                what: "the number of files in a snapshot",
                limit: limits.max_files as u64,
            });
        }
        let mut top: BTreeMap<String, Node> = BTreeMap::new();
        for entry in &walk.entries {
            let (mode, data) = match entry.metadata.kind {
                EntryKind::File => {
                    let data = root.read_file(&entry.path, limits.max_file_bytes)?;
                    let mode =
                        if entry.metadata.mode & 0o111 != 0 { EXECUTABLE_MODE } else { FILE_MODE };
                    (mode, data)
                }
                EntryKind::Symlink => (LINK_MODE, root.read_link(&entry.path)?.into_bytes()),
                EntryKind::Directory | EntryKind::Other => continue,
            };
            let id = self.write_object(ObjectKind::Blob, &data)?;
            let components: Vec<&str> = entry.path.components().collect();
            let Some((leaf, parents)) = components.split_last() else {
                continue;
            };
            let mut level = &mut top;
            for part in parents {
                let node = level
                    .entry((*part).to_owned())
                    .or_insert_with(|| Node::Directory(BTreeMap::new()));
                let Node::Directory(children) = node else {
                    return Err(CoderError::Workspace(
                        "a path is both a file and a directory".to_owned(),
                    ));
                };
                level = children;
            }
            level.insert((*leaf).to_owned(), Node::Entry { mode, id });
        }
        self.write_tree(&top)
    }

    pub fn commit(
        &self,
        tree: &ObjectId,
        parents: &[ObjectId],
        identity: &Identity,
        time: i64,
        message: &str,
    ) -> Result<ObjectId, CoderError> {
        let mut text = format!("tree {tree}\n");
        for parent in parents {
            let _ = writeln!(text, "parent {parent}");
        }
        let who = format!(
            "{} <{}> {time} +0000",
            clean_line(&identity.name),
            clean_line(&identity.email)
        );
        let _ = write!(text, "author {who}\ncommitter {who}\n\n{}\n", message.trim_end());
        self.write_object(ObjectKind::Commit, text.as_bytes())
    }

    pub fn set_branch(&self, branch: &str, id: &ObjectId) -> Result<(), CoderError> {
        if branch.is_empty()
            || branch.starts_with('-')
            || branch.contains("..")
            || !branch.chars().all(|character| {
                character.is_ascii_alphanumeric() || matches!(character, '/' | '-' | '_' | '.')
            })
        {
            return Err(CoderError::Usage(format!("{branch:?} is not a usable branch name")));
        }
        let file = self.git_dir.join("refs/heads").join(branch);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| io_error("the branch cannot be written", &error))?;
        }
        std::fs::write(&file, format!("{id}\n"))
            .map_err(|error| io_error("the branch cannot be written", &error))
    }

    pub fn point_head_at(&self, branch: &str) -> Result<(), CoderError> {
        std::fs::write(self.git_dir.join("HEAD"), format!("ref: refs/heads/{branch}\n"))
            .map_err(|error| io_error("HEAD cannot be written", &error))
    }
}

#[cfg(test)]
mod tests {
    use sysora_code::{MaterializeOptions, RelativePath, Repository, WorkspaceRoot, WriteMode};

    use super::{GitStore, Identity};
    use crate::copy::CopyLimits;
    use crate::fingerprint::digest_tree;

    fn rel(text: &str) -> RelativePath {
        RelativePath::parse(text).unwrap()
    }

    #[test]
    fn a_snapshot_committed_here_is_read_back_by_the_code_crate() {
        let directory = tempfile::tempdir().unwrap();
        let work = directory.path().join("repo");
        let root = WorkspaceRoot::create(&work).unwrap();
        root.write_file(&rel("src/lib.rs"), b"pub fn one() {}\n", false, WriteMode::CreateNew)
            .unwrap();
        root.write_file(&rel("src/a/mod.rs"), b"mod x;\n", false, WriteMode::CreateNew).unwrap();
        root.write_file(&rel("run.sh"), b"echo hi\n", true, WriteMode::CreateNew).unwrap();
        root.write_file(&rel("a-b.txt"), b"dash\n", false, WriteMode::CreateNew).unwrap();
        root.write_file(&rel("a.txt"), b"dot\n", false, WriteMode::CreateNew).unwrap();
        root.symlink(&rel("link"), "src/lib.rs").unwrap();
        let store = GitStore::init(&work, "main").unwrap();
        let limits = CopyLimits::default();
        let tree = store.snapshot(&root, &limits).unwrap();
        let first =
            store.commit(&tree, &[], &Identity::placeholder(), 1_700_000_000, "first").unwrap();
        let second = store
            .commit(&tree, &[first], &Identity::placeholder(), 1_700_000_100, "second")
            .unwrap();
        store.set_branch("main", &second).unwrap();

        let repository = Repository::open(&work).unwrap();
        let head = repository.resolve_commit("HEAD").unwrap();
        assert_eq!(head, second);
        let commit = repository.commit(&head).unwrap();
        assert_eq!(commit.tree, tree);
        assert_eq!(commit.parents, vec![first]);
        assert_eq!(commit.author.email, "coder@sysora.invalid");

        let copy_path = directory.path().join("copy");
        let copy = WorkspaceRoot::create(&copy_path).unwrap();
        repository.materialize(&tree, &copy, &MaterializeOptions::default()).unwrap();
        let original = digest_tree(&root, &|name| name == ".git", &limits).unwrap();
        let again = digest_tree(&copy, &|name| name == ".git", &limits).unwrap();
        assert_eq!(original, again);
    }

    #[test]
    fn unusable_branch_names_are_refused() {
        let directory = tempfile::tempdir().unwrap();
        let store = GitStore::init(directory.path(), "main").unwrap();
        let id = sysora_code::ObjectId::from_bytes([1; 20]);
        for bad in ["", "-x", "a..b", "a b", "a\nb"] {
            assert!(store.set_branch(bad, &id).is_err(), "{bad:?}");
        }
        assert!(store.set_branch("sysora/fix-abc", &id).is_ok());
    }

    #[test]
    fn a_second_init_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        assert!(GitStore::init(directory.path(), "main").is_ok());
        assert!(GitStore::init(directory.path(), "main").is_err());
    }
}
