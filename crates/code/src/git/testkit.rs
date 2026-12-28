use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use flate2::Compression;
use flate2::write::ZlibEncoder;
use tempfile::TempDir;

use super::id::{ObjectId, ObjectKind};
use super::repo::Repository;

pub(crate) const FILE_MODE: u32 = 0o100_644;
pub(crate) const TREE_MODE: u32 = 0o040_000;

type Entry<'a> = (&'a str, &'a [u8], u32);

pub(crate) struct Fixture {
    dir: TempDir,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let git = dir.path().join(".git");
        std::fs::create_dir_all(git.join("objects")).unwrap();
        std::fs::create_dir_all(git.join("refs/heads")).unwrap();
        std::fs::create_dir_all(git.join("refs/tags")).unwrap();
        std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(git.join("config"), "[core]\n\trepositoryformatversion = 0\n").unwrap();
        Self { dir }
    }

    pub(crate) fn path(&self) -> &Path {
        self.dir.path()
    }

    pub(crate) fn git_dir(&self) -> PathBuf {
        self.dir.path().join(".git")
    }

    pub(crate) fn write_object(&self, kind: ObjectKind, data: &[u8]) -> ObjectId {
        let id = ObjectId::hash_object(kind, data);
        let hex = id.to_hex();
        let directory = self.git_dir().join("objects").join(&hex[..2]);
        std::fs::create_dir_all(&directory).unwrap();
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(format!("{kind} {}\0", data.len()).as_bytes()).unwrap();
        encoder.write_all(data).unwrap();
        std::fs::write(directory.join(&hex[2..]), encoder.finish().unwrap()).unwrap();
        id
    }

    pub(crate) fn blob(&self, data: &[u8]) -> ObjectId {
        self.write_object(ObjectKind::Blob, data)
    }

    pub(crate) fn tree(&self, entries: &[(&str, u32, ObjectId)]) -> ObjectId {
        let mut sorted: Vec<&(&str, u32, ObjectId)> = entries.iter().collect();
        sorted.sort_by_key(|(name, mode, _)| {
            let mut key = name.as_bytes().to_vec();
            if *mode == TREE_MODE {
                key.push(b'/');
            }
            key
        });
        let mut data = Vec::new();
        for (name, mode, id) in sorted {
            data.extend_from_slice(format!("{mode:o} {name}\0").as_bytes());
            data.extend_from_slice(id.as_bytes());
        }
        self.write_object(ObjectKind::Tree, &data)
    }

    pub(crate) fn tree_from(&self, files: &[(&str, &[u8], u32)]) -> ObjectId {
        let mut direct: Vec<(String, u32, ObjectId)> = Vec::new();
        let mut directories: BTreeMap<&str, Vec<Entry<'_>>> = BTreeMap::new();
        for (path, content, mode) in files {
            match path.split_once('/') {
                Some((head, rest)) => {
                    directories.entry(head).or_default().push((rest, content, *mode));
                }
                None => direct.push(((*path).to_owned(), *mode, self.blob(content))),
            }
        }
        for (name, children) in directories {
            direct.push((name.to_owned(), TREE_MODE, self.tree_from(&children)));
        }
        let borrowed: Vec<(&str, u32, ObjectId)> =
            direct.iter().map(|(name, mode, id)| (name.as_str(), *mode, *id)).collect();
        self.tree(&borrowed)
    }

    pub(crate) fn commit_tree(
        &self,
        tree: ObjectId,
        parents: &[ObjectId],
        who: &str,
        time: i64,
        message: &str,
    ) -> ObjectId {
        let mut text = format!("tree {tree}\n");
        for parent in parents {
            let _ = writeln!(text, "parent {parent}");
        }
        let signature =
            format!("{who} <{}@example.com> {time} +0000", who.to_lowercase().replace(' ', "."));
        let _ = write!(text, "author {signature}\ncommitter {signature}\n\n{message}\n");
        self.write_object(ObjectKind::Commit, text.as_bytes())
    }

    pub(crate) fn commit(
        &self,
        files: &[(&str, &str)],
        parents: &[ObjectId],
        who: &str,
        time: i64,
        message: &str,
    ) -> ObjectId {
        let owned: Vec<(&str, &[u8], u32)> =
            files.iter().map(|(path, content)| (*path, content.as_bytes(), FILE_MODE)).collect();
        let tree = self.tree_from(&owned);
        self.commit_tree(tree, parents, who, time, message)
    }

    pub(crate) fn set_ref(&self, name: &str, id: ObjectId) {
        let path = self.git_dir().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("{id}\n")).unwrap();
    }

    pub(crate) fn open(&self) -> Repository {
        Repository::open(self.path()).unwrap()
    }
}

fn git_command(directory: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .current_dir(directory)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", directory)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null());
    command
}

pub(crate) fn git_is_available() -> bool {
    Command::new("git")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

pub(crate) struct RealRepository {
    dir: TempDir,
    clock: i64,
}

impl RealRepository {
    pub(crate) fn new() -> Option<Self> {
        if !git_is_available() {
            eprintln!("skipped: the git executable is not available on this host");
            return None;
        }
        let dir = tempfile::tempdir().unwrap();
        let repository = Self { dir, clock: 1_700_000_000 };
        repository.git(&["init", "-q", "-b", "main"]);
        repository.git(&["config", "user.name", "Test Author"]);
        repository.git(&["config", "user.email", "author@example.com"]);
        repository.git(&["config", "commit.gpgsign", "false"]);
        repository.git(&["config", "gc.auto", "0"]);
        Some(repository)
    }

    pub(crate) fn path(&self) -> &Path {
        self.dir.path()
    }

    pub(crate) fn git(&self, args: &[&str]) -> String {
        let output = git_command(self.path()).args(args).output().unwrap();
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    pub(crate) fn write(&self, path: &str, content: &str) {
        let target = self.path().join(path);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, content).unwrap();
    }

    pub(crate) fn commit_all(&mut self, who: &str, message: &str) -> String {
        self.clock += 60;
        let date = format!("{} +0000", self.clock);
        let email = format!("{}@example.com", who.to_lowercase().replace(' ', "."));
        self.git(&["add", "-A"]);
        let output = git_command(self.path())
            .args(["commit", "-q", "--allow-empty", "-m", message])
            .env("GIT_AUTHOR_NAME", who)
            .env("GIT_AUTHOR_EMAIL", &email)
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_NAME", who)
            .env("GIT_COMMITTER_EMAIL", &email)
            .env("GIT_COMMITTER_DATE", &date)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        self.git(&["rev-parse", "HEAD"]).trim().to_owned()
    }
}
