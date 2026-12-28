use serde::Serialize;
use sha2::{Digest as _, Sha256};
use sysora_code::{DiscoveryOptions, WorkspaceRoot, discover_worktree};

use crate::error::CoderError;
use crate::util::hex;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Runner {
    Cargo,
    Pytest,
    Unittest,
    GoTest,
    Node,
    Maven,
    Gradle,
    Make,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TestCommand {
    pub id: String,
    pub argv: Vec<String>,
    pub directory: Option<String>,
    pub runner: Runner,
    pub source: String,
    pub evidence: String,
}

impl TestCommand {
    pub fn display(&self) -> String {
        let line = self.argv.join(" ");
        match &self.directory {
            Some(directory) => format!("(in {directory}) {line}"),
            None => line,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct TestPlan {
    pub commands: Vec<TestCommand>,
    pub test_locations: Vec<String>,
    pub languages: Vec<String>,
    pub truncated: bool,
}

impl TestPlan {
    pub fn find(&self, id: &str) -> Option<&TestCommand> {
        self.commands.iter().find(|command| command.id == id)
    }

    pub fn select(&self, id: Option<&str>) -> Option<&TestCommand> {
        match id {
            Some(wanted) => self.find(wanted),
            None => self.commands.first(),
        }
    }
}

fn identify(argv: &[String], directory: Option<&str>) -> String {
    let mut hasher = Sha256::new();
    for word in argv {
        hasher.update(word.as_bytes());
        hasher.update([0]);
    }
    hasher.update(directory.unwrap_or("").as_bytes());
    let digest = hasher.finalize();
    format!("t{}", hex(&digest[..4]))
}

pub fn detect_runner(argv: &[String]) -> Runner {
    let words: Vec<&str> = argv.iter().map(String::as_str).collect();
    let python = |word: &str| word == "python" || word == "python3";
    match words.as_slice() {
        ["cargo", ..] => Runner::Cargo,
        ["pytest" | "py.test", ..] => Runner::Pytest,
        [first, "-m", "pytest", ..] if python(first) => Runner::Pytest,
        [first, "-m", "unittest", ..] if python(first) => Runner::Unittest,
        ["go", "test", ..] => Runner::GoTest,
        ["npm" | "yarn" | "pnpm" | "node", ..] => Runner::Node,
        ["mvn", ..] => Runner::Maven,
        ["gradle" | "./gradlew", ..] => Runner::Gradle,
        ["make", ..] => Runner::Make,
        _ => Runner::Other,
    }
}

pub fn plan(root: &WorkspaceRoot) -> Result<TestPlan, CoderError> {
    let discovery = discover_worktree(root, &DiscoveryOptions::default())?;
    let commands = discovery
        .test_commands
        .iter()
        .map(|candidate| {
            let directory = candidate.directory.as_ref().map(ToString::to_string);
            TestCommand {
                id: identify(&candidate.argv, directory.as_deref()),
                runner: detect_runner(&candidate.argv),
                argv: candidate.argv.clone(),
                directory,
                source: candidate.source.to_string(),
                evidence: candidate.evidence.clone(),
            }
        })
        .collect();
    Ok(TestPlan {
        commands,
        test_locations: discovery
            .test_locations
            .iter()
            .map(|place| place.path.to_string())
            .collect(),
        languages: discovery
            .languages
            .iter()
            .map(|share| format!("{:?}", share.language))
            .collect(),
        truncated: discovery.truncated,
    })
}

#[cfg(test)]
mod tests {
    use sysora_code::{RelativePath, WorkspaceRoot, WriteMode};

    use super::{Runner, detect_runner, plan};

    fn rel(text: &str) -> RelativePath {
        RelativePath::parse(text).unwrap()
    }

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    #[test]
    fn runners_are_recognized_from_the_command_words() {
        assert_eq!(detect_runner(&argv(&["cargo", "test"])), Runner::Cargo);
        assert_eq!(detect_runner(&argv(&["python", "-m", "pytest"])), Runner::Pytest);
        assert_eq!(
            detect_runner(&argv(&["python3", "-m", "unittest", "discover"])),
            Runner::Unittest
        );
        assert_eq!(detect_runner(&argv(&["go", "test", "./..."])), Runner::GoTest);
        assert_eq!(detect_runner(&argv(&["npm", "test"])), Runner::Node);
        assert_eq!(detect_runner(&argv(&["mvn", "test"])), Runner::Maven);
        assert_eq!(detect_runner(&argv(&["ctest"])), Runner::Other);
    }

    #[test]
    fn commands_come_from_discovery_and_have_stable_ids() {
        let directory = tempfile::tempdir().unwrap();
        let root = WorkspaceRoot::create(&directory.path().join("repo")).unwrap();
        root.write_file(
            &rel("Cargo.toml"),
            b"[package]\nname = \"x\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            false,
            WriteMode::CreateNew,
        )
        .unwrap();
        root.write_file(&rel("src/lib.rs"), b"pub fn a() {}\n", false, WriteMode::CreateNew)
            .unwrap();
        root.write_file(
            &rel("web/package.json"),
            b"{\"scripts\":{\"test\":\"node --test\"}}",
            false,
            WriteMode::CreateNew,
        )
        .unwrap();
        let first = plan(&root).unwrap();
        let second = plan(&root).unwrap();
        assert_eq!(first, second);
        assert!(
            first
                .commands
                .iter()
                .any(|command| command.runner == Runner::Cargo && command.directory.is_none())
        );
        let node = first.commands.iter().find(|command| command.runner == Runner::Node).unwrap();
        assert_eq!(node.directory.as_deref(), Some("web"));
        assert!(node.id.starts_with('t') && node.id.len() == 9);
        assert!(first.find(&node.id).is_some());
        assert!(first.find("t00000000").is_none());
        let ids: std::collections::BTreeSet<&str> =
            first.commands.iter().map(|command| command.id.as_str()).collect();
        assert_eq!(ids.len(), first.commands.len());
    }

    #[test]
    fn a_repository_without_tests_has_an_empty_plan() {
        let directory = tempfile::tempdir().unwrap();
        let root = WorkspaceRoot::create(&directory.path().join("repo")).unwrap();
        root.write_file(&rel("notes.txt"), b"hello\n", false, WriteMode::CreateNew).unwrap();
        let found = plan(&root).unwrap();
        assert_eq!(found.commands.len(), 0);
        assert!(found.select(None).is_none());
    }
}
