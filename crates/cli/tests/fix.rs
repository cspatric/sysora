#![cfg(feature = "coder")]

use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use serde_json::{Value, json};

type Check = Result<(), Box<dyn Error>>;

const FIX: &str = "--- a/calc.py\n+++ b/calc.py\n@@ -1,2 +1,2 @@\n def add(a, b):\n-    return a - b\n+    return a + b\n";
const NO_FIX: &str = "--- a/calc.py\n+++ b/calc.py\n@@ -1,2 +1,2 @@\n def add(a, b):\n-    return a - b\n+    return a * b\n";
const DESCRIPTION: &str = "error in add: wrong result, 2 + 3 gave -1";

fn key() -> String {
    format!("{}{}", "sk-", "from-the-environment-0987654321")
}

fn sysora(home: &Path, providers: &Path, arguments: &[&str]) -> Result<Output, Box<dyn Error>> {
    Ok(Command::new(env!("CARGO_BIN_EXE_sysora"))
        .arg("--providers")
        .arg(providers)
        .args(arguments)
        .env_remove("SYSORA_CONFIG")
        .env_remove("SYSORA_PROVIDERS")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_STATE_HOME")
        .env("HOME", home)
        .env("SYSORA_TEST_KEY", key())
        .output()?)
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn code(output: &Output) -> Result<i32, Box<dyn Error>> {
    output.status.code().ok_or_else(|| "the process was killed by a signal".into())
}

fn path_text(path: &Path) -> Result<&str, Box<dyn Error>> {
    path.to_str().ok_or_else(|| "a path is not UTF-8".into())
}

fn write_repository(directory: &Path) -> Check {
    fs::create_dir_all(directory)?;
    fs::write(directory.join("calc.py"), "def add(a, b):\n    return a - b\n")?;
    fs::write(
        directory.join("test_calc.py"),
        "import unittest\n\nimport calc\n\n\nclass AddTest(unittest.TestCase):\n    def test_add(self):\n        self.assertEqual(calc.add(2, 3), 5)\n\n\nif __name__ == \"__main__\":\n    unittest.main()\n",
    )?;
    fs::write(
        directory.join("pyproject.toml"),
        "[project]\nname = \"calc\"\nversion = \"0.1.0\"\n",
    )?;
    Ok(())
}

fn snapshot(directory: &Path) -> Result<BTreeMap<String, Vec<u8>>, Box<dyn Error>> {
    let mut found = BTreeMap::new();
    let mut pending = vec![directory.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in fs::read_dir(&next)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                pending.push(path);
            } else {
                let name = path.strip_prefix(directory)?.to_string_lossy().into_owned();
                found.insert(name, fs::read(&path)?);
            }
        }
    }
    Ok(found)
}

fn sandbox_ready(home: &Path, providers: &Path) -> Result<bool, Box<dyn Error>> {
    let python = Command::new("python3").arg("--version").output();
    if !python.is_ok_and(|output| output.status.success()) {
        return Ok(false);
    }
    let output = Command::new(env!("CARGO_BIN_EXE_sysora"))
        .arg("--providers")
        .arg(providers)
        .args(["sandbox", "run", "--tier", "namespace", "--", "/bin/true"])
        .current_dir(home)
        .env("HOME", home)
        .output()?;
    Ok(output.status.success())
}

fn read_request(stream: &mut std::net::TcpStream) -> String {
    let mut data = Vec::new();
    let mut chunk = vec![0_u8; 16_384];
    let mut needed = None;
    loop {
        let read = stream.read(&mut chunk).unwrap_or(0);
        if read == 0 {
            break;
        }
        data.extend_from_slice(&chunk[..read]);
        let text = String::from_utf8_lossy(&data).into_owned();
        if let Some(split) = text.find("\r\n\r\n") {
            let length = *needed.get_or_insert_with(|| {
                text[..split]
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase().strip_prefix("content-length:").map(str::to_owned)
                    })
                    .and_then(|value| value.trim().parse::<usize>().ok())
                    .unwrap_or(0)
            });
            if data.len() >= split + 4 + length {
                break;
            }
        }
    }
    String::from_utf8_lossy(&data).into_owned()
}

fn last_diff_reference(request: &str) -> Option<String> {
    let found: Vec<(usize, &str)> = request.match_indices("diff:").collect();
    found.into_iter().rev().find_map(|(at, _)| {
        let candidate = request.get(at..at + 21)?;
        candidate[5..].bytes().all(|byte| byte.is_ascii_hexdigit()).then(|| candidate.to_owned())
    })
}

struct Mock {
    endpoint: String,
    posts: Arc<AtomicUsize>,
}

fn serve(
    script: impl Fn(usize, &str) -> Vec<(String, Value)> + Send + Sync + 'static,
) -> Result<Mock, Box<dyn Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let posts = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&posts);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let request = read_request(&mut stream);
            let body = if request.starts_with("POST") {
                let turn = counter.fetch_add(1, Ordering::SeqCst);
                let calls = script(turn, &request);
                let wire: Vec<Value> = calls
                    .iter()
                    .enumerate()
                    .map(|(index, (name, arguments))| {
                        json!({
                            "id": format!("call_{turn}_{index}"),
                            "type": "function",
                            "function": {"name": name, "arguments": arguments.to_string()}
                        })
                    })
                    .collect();
                json!({
                    "id": "mock",
                    "object": "chat.completion",
                    "model": "test-model",
                    "choices": [{
                        "index": 0,
                        "message": {"role": "assistant", "content": null, "tool_calls": wire},
                        "finish_reason": "tool_calls"
                    }],
                    "usage": {"prompt_tokens": 900, "completion_tokens": 60, "total_tokens": 960}
                })
                .to_string()
            } else {
                r#"{"data":[{"id":"test-model"}]}"#.to_owned()
            };
            let reply = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    Ok(Mock { endpoint: format!("http://127.0.0.1:{port}/v1"), posts })
}

fn configure(home: &Path, providers: &Path, endpoint: &str) -> Check {
    let add = sysora(
        home,
        providers,
        &[
            "config",
            "provider",
            "add",
            "local-openai",
            "--kind",
            "openai",
            "--class",
            "local",
            "--model",
            "test-model",
            "--endpoint",
            endpoint,
            "--api-key",
            "env:SYSORA_TEST_KEY",
            "--context-window",
            "200000",
        ],
    )?;
    assert!(add.status.success(), "{}", text(&add));
    let file = fs::read_to_string(providers)?;
    fs::write(
        providers,
        file.replace("context_window = 200000\n", "context_window = 200000\ntool_calling = true\n"),
    )?;
    let role = sysora(
        home,
        providers,
        &["config", "agent", "set", "coder", "--provider", "local-openai"],
    )?;
    assert!(role.status.success(), "{}", text(&role));
    Ok(())
}

struct World {
    home: tempfile::TempDir,
    providers: PathBuf,
    repository: PathBuf,
    audit: PathBuf,
}

impl World {
    fn new() -> Result<Self, Box<dyn Error>> {
        let home = tempfile::tempdir()?;
        let providers = home.path().join("providers.toml");
        let repository = home.path().join("project");
        write_repository(&repository)?;
        let audit = home.path().join("audit");
        let init =
            sysora(home.path(), &providers, &["audit", "init", "--dir", path_text(&audit)?])?;
        assert!(init.status.success(), "{}", text(&init));
        Ok(Self { home, providers, repository, audit })
    }

    fn fix(&self, extra: &[&str]) -> Result<Output, Box<dyn Error>> {
        let root = self.home.path().join("workspaces");
        let sessions = self.home.path().join("sessions");
        let mut arguments = vec![
            "fix",
            DESCRIPTION,
            "--repo",
            path_text(&self.repository)?,
            "--workspace-root",
            path_text(&root)?,
            "--audit-dir",
            path_text(&self.audit)?,
            "--sessions-dir",
            path_text(&sessions)?,
            "--program-alias",
            "python=python3",
            "--json",
        ];
        arguments.extend_from_slice(extra);
        sysora(self.home.path(), &self.providers, &arguments)
    }

    fn run(&self, extra: &[&str]) -> Result<Output, Box<dyn Error>> {
        let output = self.home.path().join("artifacts");
        let mut arguments = vec!["--output", path_text(&output)?, "--repetitions", "2"];
        arguments.extend_from_slice(extra);
        self.fix(&arguments)
    }

    fn test_id(&self) -> Result<String, Box<dyn Error>> {
        let output = sysora(
            self.home.path(),
            &self.providers,
            &[
                "fix",
                DESCRIPTION,
                "--repo",
                path_text(&self.repository)?,
                "--workspace-root",
                path_text(&self.home.path().join("dry"))?,
                "--dry-run",
                "--json",
            ],
        )?;
        assert_eq!(code(&output)?, 0, "{}", text(&output));
        let value: Value = serde_json::from_slice(&output.stdout)?;
        let id = value["commands"][0]["id"].as_str().ok_or("no test command was discovered")?;
        Ok(id.to_owned())
    }
}

fn fixing_script(id: String, patch: &'static str) -> impl Fn(usize, &str) -> Vec<(String, Value)> {
    move |turn, request| match turn {
        0 => vec![("patch__apply".to_owned(), json!({"patch": patch}))],
        1 => vec![("tests__run".to_owned(), json!({"test_id": id}))],
        2 => vec![("diff__show".to_owned(), json!({}))],
        _ => {
            let reference = last_diff_reference(request).unwrap_or_default();
            vec![(
                "finish".to_owned(),
                json!({"answer": "add subtracted instead of adding", "citations": [reference]}),
            )]
        }
    }
}

#[test]
fn a_dry_run_shows_the_plan_and_sends_runs_and_writes_nothing() -> Check {
    let world = World::new()?;
    let before = snapshot(&world.repository)?;
    let shown = sysora(
        world.home.path(),
        &world.providers,
        &[
            "fix",
            DESCRIPTION,
            "--repo",
            path_text(&world.repository)?,
            "--workspace-root",
            path_text(&world.home.path().join("ws"))?,
            "--dry-run",
        ],
    )?;
    assert_eq!(code(&shown)?, 0, "{}", text(&shown));
    let words = text(&shown);
    assert!(words.contains("nothing is sent"), "{words}");
    assert!(words.contains("python -m unittest discover"), "{words}");
    assert!(words.contains("<incident-data>"), "{words}");
    let json = sysora(
        world.home.path(),
        &world.providers,
        &[
            "fix",
            DESCRIPTION,
            "--repo",
            path_text(&world.repository)?,
            "--workspace-root",
            path_text(&world.home.path().join("ws"))?,
            "--dry-run",
            "--json",
        ],
    )?;
    let value: Value = serde_json::from_slice(&json.stdout)?;
    assert_eq!(value["sends_nothing"], json!(true));
    assert_eq!(value["runs_nothing"], json!(true));
    assert_eq!(value["located"], json!(true));
    assert_eq!(value["location"]["candidates"][0]["path"], json!("calc.py"));
    assert!(!world.providers.exists());
    assert_eq!(snapshot(&world.repository)?, before);
    let leftovers = fs::read_dir(world.home.path().join("ws"))?.count();
    assert_eq!(leftovers, 0);
    assert!(!world.home.path().join("artifacts").exists());
    Ok(())
}

#[test]
fn the_repository_is_required_and_bad_options_are_refused_before_anything_is_copied() -> Check {
    let world = World::new()?;
    let missing = sysora(world.home.path(), &world.providers, &["fix", DESCRIPTION])?;
    assert_eq!(code(&missing)?, 2, "{}", text(&missing));
    assert!(text(&missing).contains("--repo"), "{}", text(&missing));
    let tier = world.fix(&["--tier", "ring0", "--dry-run"])?;
    assert_eq!(code(&tier)?, 1, "{}", text(&tier));
    assert!(text(&tier).contains("--tier must be"), "{}", text(&tier));
    let pair = world.fix(&["--env", "NO_EQUALS_SIGN", "--dry-run"])?;
    assert_eq!(code(&pair)?, 1, "{}", text(&pair));
    assert!(text(&pair).contains("NAME=VALUE"), "{}", text(&pair));
    let runs = world.fix(&["--repetitions", "0", "--dry-run"])?;
    assert_eq!(code(&runs)?, 1, "{}", text(&runs));
    let inside = world.fix(&["--output", path_text(&world.repository.join("out"))?])?;
    assert_eq!(code(&inside)?, 1, "{}", text(&inside));
    assert!(text(&inside).contains("output directory"), "{}", text(&inside));
    assert!(!world.repository.join("out").exists());
    let absent =
        sysora(world.home.path(), &world.providers, &["fix", "missing/case.json", "--repo", "."])?;
    assert_eq!(code(&absent)?, 1, "{}", text(&absent));
    assert!(text(&absent).contains("is not a file"), "{}", text(&absent));
    Ok(())
}

#[test]
fn a_model_fix_is_verified_in_a_private_copy_and_leaves_the_repository_alone() -> Check {
    let world = World::new()?;
    if !sandbox_ready(world.home.path(), &world.providers)? {
        println!("skipped: this host has no namespace sandbox or no python3");
        return Ok(());
    }
    let mock = serve(fixing_script(world.test_id()?, FIX))?;
    configure(world.home.path(), &world.providers, &mock.endpoint)?;
    let before = snapshot(&world.repository)?;
    let output = world.run(&[])?;
    assert_eq!(code(&output)?, 0, "{}", text(&output));
    let report: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(report["status"], json!("verified"), "{report}");
    assert_eq!(report["verified"], json!(true));
    assert_eq!(report["schema"], json!(1));
    assert_eq!(report["patch"]["files"][0]["path"], json!("calc.py"));
    assert_eq!(report["integrity"]["base_unchanged"], json!(true));
    assert_eq!(report["integrity"]["source_unchanged"], json!(true));
    assert!(report["verification"]["fixed"][0].is_string(), "{report}");
    assert_eq!(snapshot(&world.repository)?, before);
    assert_eq!(mock.posts.load(Ordering::SeqCst), 4);
    let artifacts = world.home.path().join("artifacts");
    let patch_name = report["artifacts"]["patch"].as_str().ok_or("no patch artifact")?;
    let patch = fs::read_to_string(artifacts.join(patch_name))?;
    assert!(patch.contains("+    return a + b"), "{patch}");
    for key in ["patch", "report", "summary"] {
        let name = report["artifacts"][key].as_str().ok_or("an artifact name is missing")?;
        assert!(artifacts.join(name).is_file(), "{name}");
    }
    let leftovers = fs::read_dir(world.home.path().join("workspaces"))?.count();
    assert_eq!(leftovers, 0);
    let audited = sysora(
        world.home.path(),
        &world.providers,
        &["audit", "show", "--dir", path_text(&world.audit)?, "--last", "200", "--json"],
    )?;
    let log = text(&audited);
    for expected in ["tool_requested", "policy_decided", "model_requested"] {
        assert!(log.contains(expected), "{expected} is missing from the audit log: {log}");
    }
    Ok(())
}

#[test]
fn a_patch_that_does_not_fix_the_defect_is_reported_as_not_verified_with_its_own_exit_code() -> Check
{
    let world = World::new()?;
    if !sandbox_ready(world.home.path(), &world.providers)? {
        println!("skipped: this host has no namespace sandbox or no python3");
        return Ok(());
    }
    let mock = serve(fixing_script(world.test_id()?, NO_FIX))?;
    configure(world.home.path(), &world.providers, &mock.endpoint)?;
    let output = world.run(&[])?;
    assert_eq!(code(&output)?, 4, "{}", text(&output));
    let report: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(report["status"], json!("unverified"), "{report}");
    assert_eq!(report["verified"], json!(false));
    assert!(report["patch"].is_object());
    Ok(())
}

#[test]
fn tests_that_cannot_run_end_the_job_without_a_model_call_and_without_a_verified_patch() -> Check {
    let world = World::new()?;
    let mock = serve(|_, _| Vec::new())?;
    configure(world.home.path(), &world.providers, &mock.endpoint)?;
    let output = world.run(&["--tier", "microvm"])?;
    assert_eq!(code(&output)?, 5, "{}", text(&output));
    let report: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(report["status"], json!("not_verifiable"), "{report}");
    assert_eq!(report["verified"], json!(false));
    assert!(report["patch"].is_null());
    assert_eq!(mock.posts.load(Ordering::SeqCst), 0);
    Ok(())
}

fn word_after<'a>(text: &'a str, marker: &str) -> Option<&'a str> {
    let start = text.find(marker)? + marker.len();
    text[start..].split(|character: char| !character.is_ascii_alphanumeric()).next()
}

fn eval_script(output: PathBuf) -> impl Fn(usize, &str) -> Vec<(String, Value)> {
    move |_, request| {
        let finished = request.matches("\"role\":\"tool\"").count();
        let task = [
            ("stats/window.py", "python-window"),
            ("stats/limits.py", "python-limits"),
            ("src/window.js", "javascript-window"),
            ("src/limits.js", "javascript-limits"),
            ("src/window.rs", "rust-window"),
            ("src/limits.rs", "rust-limits"),
        ]
        .iter()
        .find(|(needle, _)| request.contains(needle))
        .map_or("python-window", |(_, task)| task);
        match finished {
            0 => {
                let patch =
                    fs::read_to_string(output.join("tasks").join(task).join("solution.patch"))
                        .unwrap_or_default();
                vec![("patch__apply".to_owned(), json!({"patch": patch}))]
            }
            1 => {
                let id = word_after(request, "test command ").unwrap_or_default();
                vec![("tests__run".to_owned(), json!({"test_id": id}))]
            }
            2 => vec![("diff__show".to_owned(), json!({}))],
            _ => {
                let reference = last_diff_reference(request).unwrap_or_default();
                vec![(
                    "finish".to_owned(),
                    json!({"answer": "the boundary was off by one", "citations": [reference]}),
                )]
            }
        }
    }
}

#[test]
fn the_evaluation_runs_the_baselines_for_real_and_the_model_arm_through_a_scripted_provider()
-> Check {
    let world = World::new()?;
    if !sandbox_ready(world.home.path(), &world.providers)? {
        println!("skipped: this host has no namespace sandbox or no python3");
        return Ok(());
    }
    let output = world.home.path().join("evaluation");
    let mock = serve(eval_script(output.clone()))?;
    configure(world.home.path(), &world.providers, &mock.endpoint)?;
    let sessions = world.home.path().join("sessions");
    let result = sysora(
        world.home.path(),
        &world.providers,
        &[
            "fix",
            "eval",
            "--output",
            path_text(&output)?,
            "--program-alias",
            "python=python3",
            "--audit-dir",
            path_text(&world.audit)?,
            "--sessions-dir",
            path_text(&sessions)?,
            "--provider",
            "local-openai",
            "--json",
        ],
    )?;
    assert_eq!(code(&result)?, 0, "{}", text(&result));
    let value: Value = serde_json::from_slice(&result.stdout)?;
    let tasks = value["tasks"].as_array().ok_or("no tasks")?;
    assert_eq!(tasks.len(), 6);
    let valid = u32::try_from(tasks.iter().filter(|task| task["valid"] == json!(true)).count())?;
    let valid_last = u32::try_from(
        tasks
            .iter()
            .filter(|task| {
                task["valid"] == json!(true) && task["defect_in_last_commit"] == json!(true)
            })
            .count(),
    )?;
    assert!(valid >= 2, "{value}");
    let arms = value["scorecard"]["arms"].as_array().ok_or("no arms")?;
    let hits = |name: &str| {
        arms.iter().find(|arm| arm["arm"] == json!(name)).map(|arm| arm["resolved"]["hits"].clone())
    };
    assert_eq!(hits("no_patch"), Some(json!(0.0)));
    assert_eq!(hits("reference_solution"), Some(json!(f64::from(valid))));
    assert_eq!(hits("revert_last_commit"), Some(json!(f64::from(valid_last))));
    let model = &value["scorecard"]["model"];
    assert_eq!(model["sessions"], json!(valid), "{value}");
    assert_eq!(model["resolved_but_not_verified"], json!(valid), "{value}");
    assert_eq!(model["verified_and_resolved"], json!(0), "{value}");
    assert_eq!(model["verified_but_not_resolved"], json!(0));
    assert_eq!(model["reported_verified"], json!(0));
    assert_eq!(model["sources_changed"], json!(0));
    assert_eq!(
        Some(u64::try_from(mock.posts.load(Ordering::SeqCst))?),
        model["tool_calls"].as_u64()
    );
    assert!(output.join("result.json").is_file());
    let again = sysora(
        world.home.path(),
        &world.providers,
        &["fix", "eval", "--output", path_text(&output)?, "--program-alias", "python=python3"],
    )?;
    assert_eq!(code(&again)?, 1, "{}", text(&again));
    assert!(text(&again).contains("is not empty"), "{}", text(&again));
    Ok(())
}

#[test]
fn the_evaluation_without_a_provider_never_calls_a_model() -> Check {
    let world = World::new()?;
    if !sandbox_ready(world.home.path(), &world.providers)? {
        println!("skipped: this host has no namespace sandbox or no python3");
        return Ok(());
    }
    let output = world.home.path().join("evaluation");
    let result = sysora(
        world.home.path(),
        &world.providers,
        &["fix", "eval", "--output", path_text(&output)?, "--program-alias", "python=python3"],
    )?;
    assert_eq!(code(&result)?, 0, "{}", text(&result));
    let shown = text(&result);
    assert!(shown.contains("model: not run"), "{shown}");
    assert!(shown.contains("revert_last_commit"), "{shown}");
    assert!(!world.providers.exists());
    Ok(())
}
