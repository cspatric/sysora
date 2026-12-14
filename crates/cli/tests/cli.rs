#[cfg(test)]
mod support;

use std::fs;
use std::io::Read;
use std::time::Duration;

use support::{
    Fixture, spawn_run, sysora, sysora_with, terminate, text, wait_for_exit, wait_until,
};
use sysora_agent::{Agent, Config, StatusFile};
use sysora_telemetry::Timestamp;

const FAST_RULE: &str = r#"
[observers.threshold]
defaults = false

[[observers.threshold.rules]]
id = "test.memory"
description = "Memory is high"
metric = "mem.used_percent"
domain = "memory"
comparison = "above"
warning = 90.0
raise_after = 1
"#;

#[test]
fn version_prints_the_package_version() {
    let output = sysora(&["version"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(text(&output.stdout).starts_with(&format!("sysora {} (", env!("CARGO_PKG_VERSION"))));
    let flag = sysora(&["--version"]);
    assert_eq!(text(&flag.stdout).trim(), format!("sysora {}", env!("CARGO_PKG_VERSION")));
}

#[test]
fn running_without_a_command_is_a_usage_error() {
    let output = sysora(&[]);
    assert_eq!(output.status.code(), Some(2));
    assert!(text(&output.stderr).contains("Usage"));
}

#[test]
fn an_unknown_command_is_a_usage_error() {
    assert_eq!(sysora(&["explode"]).status.code(), Some(2));
}

#[test]
fn config_check_accepts_a_valid_file_and_rejects_an_invalid_one() {
    let fixture = Fixture::new();
    let good = fixture.config("");
    let output = sysora_with(&good, &["config", "check"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(text(&output.stdout).starts_with("configuration is valid ("));
    let bad = fixture.root().join("bad.toml");
    fs::write(&bad, "[agent]\ninterval = \"0s\"\n").unwrap();
    let output = sysora_with(&bad, &["config", "check"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("agent.interval"), "{}", text(&output.stderr));
}

#[test]
fn an_unknown_configuration_key_is_reported_with_its_name() {
    let fixture = Fixture::new();
    let path = fixture.root().join("typo.toml");
    fs::write(&path, "[agent]\ninterwal = \"5s\"\n").unwrap();
    let output = sysora_with(&path, &["config", "check"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("interwal"));
}

#[test]
fn a_missing_explicit_configuration_is_an_error() {
    let fixture = Fixture::new();
    let output = sysora_with(&fixture.root().join("absent.toml"), &["config", "check"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("absent.toml"));
}

#[test]
fn config_show_prints_the_effective_configuration() {
    let fixture = Fixture::new();
    let path = fixture.config("");
    let output = sysora_with(&path, &["config", "show"]);
    assert_eq!(output.status.code(), Some(0));
    let shown = Config::from_toml(&text(&output.stdout)).unwrap();
    assert_eq!(shown.agent.interval, Duration::from_secs(1));
    assert!(!shown.models.enabled);
}

#[test]
fn snapshot_prints_the_metrics_of_the_configured_host() {
    let fixture = Fixture::new();
    fixture.set_memory_used(75);
    let path = fixture.config("");
    let output =
        sysora_with(&path, &["snapshot", "--wait", "0s", "--format", "json", "--match", "mem."]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let lines: Vec<serde_json::Value> =
        text(&output.stdout).lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let used = lines.iter().find(|line| line["metric"] == "mem.used_percent").unwrap();
    assert_eq!(used["value"], 75.0);
    assert!(lines.iter().all(|line| line["metric"].as_str().unwrap().starts_with("mem.")));
    let plain = sysora_with(&path, &["snapshot", "--wait", "0s", "--match", "mem.used"]);
    assert_eq!(text(&plain.stdout), "mem.used_percent  75 %\n");
}

#[test]
fn doctor_passes_on_a_usable_host_and_fails_on_an_empty_one() {
    let fixture = Fixture::new();
    fixture.set_memory_used(40);
    let path = fixture.config("");
    let output = sysora_with(&path, &["doctor"]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stdout));
    let report = text(&output.stdout);
    assert!(report.contains("collector memory"), "{report}");
    assert!(report.contains("0 failures"), "{report}");
    let empty = Fixture::new();
    let output = sysora_with(&empty.config(""), &["doctor"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stdout).contains("FAIL"));
}

#[test]
fn health_and_status_follow_the_status_file() {
    let fixture = Fixture::new();
    fixture.set_memory_used(40);
    let path = fixture.config("");
    let unhealthy = sysora_with(&path, &["health"]);
    assert_eq!(unhealthy.status.code(), Some(1));
    assert!(text(&unhealthy.stderr).starts_with("unhealthy: "));
    assert_eq!(sysora_with(&path, &["status"]).status.code(), Some(1));

    let mut agent = Agent::new(Config::load(&path).unwrap()).unwrap();
    agent.tick(Timestamp::now());
    assert_eq!(sysora_with(&path, &["health"]).status.code(), Some(0));
    let status = sysora_with(&path, &["status"]);
    assert_eq!(status.status.code(), Some(0));
    assert!(text(&status.stdout).contains("running, updated"), "{}", text(&status.stdout));
    let json = sysora_with(&path, &["status", "--format", "json"]);
    let parsed: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(parsed["running"], true);
    assert_eq!(parsed["ticks"], 1);

    agent.stop();
    let stopped = sysora_with(&path, &["health"]);
    assert_eq!(stopped.status.code(), Some(1));
    assert!(text(&stopped.stderr).contains("stopped"));
}

#[test]
fn models_commands_cope_with_a_missing_pack() {
    let fixture = Fixture::new();
    let path = fixture
        .config_with_models("[models]\nenabled = true\ndir = \"/nonexistent/sysora/models\"", "");
    let list = sysora_with(&path, &["models", "list"]);
    assert_eq!(list.status.code(), Some(0));
    assert!(text(&list.stdout).starts_with("no model pack at /nonexistent/sysora/models"));
    let verify = sysora_with(&path, &["models", "verify"]);
    assert_eq!(verify.status.code(), Some(1));
}

#[test]
fn run_observes_the_host_until_it_is_terminated() {
    let fixture = Fixture::new();
    fixture.set_memory_used(95);
    let path = fixture.config(FAST_RULE);
    let mut child = spawn_run(&path);
    let records = fixture.records_path();
    let seen = wait_until(Duration::from_secs(20), || {
        fs::read_to_string(&records).is_ok_and(|content| content.contains("test.memory"))
    });
    assert!(seen, "no finding was recorded");
    terminate(&child);
    let status = wait_for_exit(&mut child, Duration::from_secs(20));
    let mut stderr = String::new();
    child.stderr.take().unwrap().read_to_string(&mut stderr).unwrap();
    assert_eq!(status.and_then(|status| status.code()), Some(0), "{stderr}");
    let report = StatusFile::new(fixture.status_path()).read().unwrap();
    assert!(!report.running);
    assert!(report.ticks >= 1);
    let content = fs::read_to_string(&records).unwrap();
    let first: serde_json::Value = serde_json::from_str(content.lines().next().unwrap()).unwrap();
    assert_eq!(first["record"], "finding");
    assert_eq!(first["rule"], "test.memory");
    assert_eq!(first["resource"]["service.name"], "sysora-agent");
}

#[test]
fn status_shows_the_recorder_when_it_is_on() {
    let fixture = Fixture::new();
    fixture.set_memory_used(40);
    let trace = fixture.root().join("trace.jsonl");
    let path =
        fixture.config(&format!("[recorder]\nenabled = true\npath = \"{}\"\n", trace.display()));
    let mut agent = Agent::new(Config::load(&path).unwrap()).unwrap();
    agent.tick(Timestamp::now());
    agent.tick(Timestamp::now());
    let status = sysora_with(&path, &["status"]);
    let stdout = text(&status.stdout);
    assert_eq!(status.status.code(), Some(0));
    assert!(stdout.contains("recorder     2 rounds,"), "{stdout}");
    assert!(stdout.contains("trace.jsonl"), "{stdout}");
    let json = sysora_with(&path, &["status", "--format", "json"]);
    let parsed: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(parsed["recorder"]["rounds"], 2);
    let plain = Fixture::new();
    plain.set_memory_used(40);
    let plain_path = plain.config("");
    Agent::new(Config::load(&plain_path).unwrap()).unwrap().tick(Timestamp::now());
    assert!(!text(&sysora_with(&plain_path, &["status"]).stdout).contains("recorder"));
}
