#![cfg(test)]

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn sysora(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sysora"))
        .args(arguments)
        .env_remove("SYSORA_CONFIG")
        .output()
        .unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn git(directory: &Path, arguments: &[&str]) {
    let status = Command::new("git")
        .args(["-c", "user.name=Tester", "-c", "user.email=tester@example.com"])
        .args(["-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main"])
        .args(arguments)
        .current_dir(directory)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .status()
        .unwrap();
    assert!(status.success(), "git {arguments:?}");
}

fn repository() -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init", "-q"]);
    fs::write(
        directory.path().join("lib.rs"),
        "pub fn first_function() {}\n\npub struct Holder;\n",
    )
    .unwrap();
    fs::write(directory.path().join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
    git(directory.path(), &["add", "."]);
    git(directory.path(), &["commit", "-q", "-m", "first commit"]);
    fs::write(
        directory.path().join("lib.rs"),
        "pub fn first_function() {}\n\npub struct Holder;\n\npub fn second_function() {}\n",
    )
    .unwrap();
    git(directory.path(), &["commit", "-q", "-am", "second commit"]);
    directory
}

#[test]
fn code_commands_read_a_repository() {
    let repo = repository();
    let path = repo.path().to_str().unwrap();
    let found = sysora(&["code", "search", "second_function", "--literal", "--repo", path]);
    assert!(found.status.success(), "{}", stderr(&found));
    assert!(stdout(&found).contains("lib.rs:5:"), "{}", stdout(&found));
    let none = sysora(&["code", "search", "absent_text_zzz", "--repo", path]);
    assert!(!none.status.success());
    let json = sysora(&["code", "search", "Holder", "--repo", path, "--format", "json"]);
    let value: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(value["matches"][0]["line"], 3);
    let symbols = sysora(&["code", "symbols", "second", "--repo", path]);
    assert!(stdout(&symbols).contains("second_function"), "{}", stdout(&symbols));
    let outline = sysora(&["code", "outline", "lib.rs", "--repo", path]);
    assert!(stdout(&outline).contains("first_function"), "{}", stdout(&outline));
    let log = sysora(&["code", "log", "--repo", path]);
    let listing = stdout(&log);
    assert!(listing.contains("second commit") && listing.contains("first commit"), "{listing}");
    let blame = sysora(&["code", "blame", "lib.rs", "--repo", path]);
    assert!(stdout(&blame).contains("second_function"), "{}", stdout(&blame));
    let discover = sysora(&["code", "discover", "--repo", path]);
    assert!(stdout(&discover).contains("Cargo.toml"), "{}", stdout(&discover));
}

#[test]
fn code_commands_refuse_paths_that_leave_the_repository() {
    let repo = repository();
    let path = repo.path().to_str().unwrap();
    for escaping in ["../outside", "/etc/passwd", "a/../../b"] {
        let output = sysora(&["code", "outline", escaping, "--repo", path]);
        assert!(!output.status.success(), "{escaping}");
        assert!(stderr(&output).starts_with("error:"), "{}", stderr(&output));
        let output = sysora(&["code", "search", "x", "--path", escaping, "--repo", path]);
        assert!(!output.status.success(), "{escaping}");
    }
}

#[test]
fn sandbox_check_reports_every_backend_honestly() {
    let output = sysora(&["sandbox", "check", "--format", "json"]);
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let backends = value["backends"].as_array().unwrap();
    assert_eq!(backends.len(), 5);
    let microvm = backends.iter().find(|item| item["backend"] == "micro_vm").unwrap();
    assert_eq!(microvm["state"]["state"], "unavailable");
}

#[test]
fn sandbox_run_refuses_a_tier_that_is_not_reached_and_runs_otherwise() {
    let workspace = tempfile::tempdir().unwrap();
    let directory = workspace.path().to_str().unwrap();
    let refused = sysora(&[
        "sandbox",
        "run",
        "--tier",
        "microvm",
        "--workspace",
        directory,
        "--",
        "/bin/true",
    ]);
    assert!(!refused.status.success());
    assert!(stderr(&refused).starts_with("error:"), "{}", stderr(&refused));
    let invalid = sysora(&["sandbox", "run", "--tier", "bogus", "--", "/bin/true"]);
    assert!(!invalid.status.success());
    let check = sysora(&["sandbox", "check", "--format", "json"]);
    let value: serde_json::Value = serde_json::from_slice(&check.stdout).unwrap();
    let available = value["backends"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["tier"] == "process" && item["state"]["state"] == "available");
    if !available {
        return;
    }
    let ran = sysora(&[
        "sandbox",
        "run",
        "--tier",
        "process",
        "--workspace",
        directory,
        "--format",
        "json",
        "--",
        "/bin/echo",
        "inside",
    ]);
    assert!(ran.status.success(), "{} {}", stdout(&ran), stderr(&ran));
    let value: serde_json::Value = serde_json::from_slice(&ran.stdout).unwrap();
    assert_eq!(value["stdout"]["text"], "inside\n");
    assert_eq!(value["exit"]["kind"], "exited");
}

#[test]
fn mcp_token_and_serve_work_over_stdio_and_audit_every_call() {
    let state = tempfile::tempdir().unwrap();
    let token = sysora(&["mcp", "token"]);
    let shown = stdout(&token);
    assert!(shown.contains("token") && shown.contains("sha256"), "{shown}");
    let repo = repository();
    let mut child = Command::new(env!("CARGO_BIN_EXE_sysora"))
        .args(["mcp", "serve", "--repo", repo.path().to_str().unwrap()])
        .env_remove("SYSORA_CONFIG")
        .env("XDG_STATE_HOME", state.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input
        .write_all(
            concat!(
                r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
                "\n",
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"code.search","arguments":{"pattern":"second_function","literal":true}}}"#,
                "\n",
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"patch.apply","arguments":{}}}"#,
                "\n",
            )
            .as_bytes(),
        )
        .unwrap();
    drop(input);
    let output = child.wait_with_output().unwrap();
    let lines: Vec<serde_json::Value> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let names: Vec<&str> = lines[0]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["code.log", "code.search", "incidents.case_file", "incidents.list"]);
    assert!(lines[1]["result"]["content"][0]["text"].as_str().unwrap().contains("lib.rs"));
    assert!(lines[2].get("error").is_some());
    let audit = fs::read_to_string(state.path().join("sysora").join("mcp-audit.jsonl")).unwrap();
    assert_eq!(audit.lines().count(), 3);
    assert!(audit.contains("code.search") && audit.contains("patch.apply"));
}

#[test]
fn mcp_servers_lists_the_allowlist_and_rejects_a_bad_tooling_file() {
    let directory = tempfile::tempdir().unwrap();
    let good = directory.path().join("tooling.toml");
    fs::write(
        &good,
        "[[servers]]\nname = \"files\"\nkind = \"stdio\"\ncommand = \"/usr/bin/example\"\n",
    )
    .unwrap();
    let listed = sysora(&["mcp", "servers", "--tooling", good.to_str().unwrap()]);
    assert!(stdout(&listed).contains("files"), "{}", stdout(&listed));
    let bad = directory.path().join("bad.toml");
    fs::write(&bad, "[serve]\nbind = \"0.0.0.0:7777\"\n").unwrap();
    let refused = sysora(&["mcp", "servers", "--tooling", bad.to_str().unwrap()]);
    assert!(!refused.status.success());
    let unknown = directory.path().join("unknown.toml");
    fs::write(&unknown, "mystery = 1\n").unwrap();
    assert!(!sysora(&["mcp", "servers", "--tooling", unknown.to_str().unwrap()]).status.success());
}
