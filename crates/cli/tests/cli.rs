#[cfg(test)]
#[allow(dead_code)]
mod support;

use std::fs;
use std::io::Read;
use std::time::Duration;

use support::{
    Fixture, spawn_run, sysora, sysora_home, sysora_with, terminate, text, wait_for_exit,
    wait_until, write_trace,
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
fn replay_prints_the_records_a_trace_produces_and_a_summary() {
    let fixture = Fixture::new();
    let trace = fixture.root().join("trace.jsonl");
    write_trace(&trace, 5, 95.0);
    let path = fixture.config(FAST_RULE);
    let output = sysora_with(&path, &["replay", trace.to_str().unwrap()]);
    let stdout = text(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(stdout.contains("finding"), "{stdout}");
    assert!(stdout.contains("raised"), "{stdout}");
    assert!(stdout.contains("test.memory"), "{stdout}");
    assert!(
        stdout.contains("replayed 5 rounds from 2023-11-14 22:13:20Z to 2023-11-14 22:14:00Z"),
        "{stdout}"
    );
    assert!(!fixture.records_path().exists());
    assert!(!fixture.status_path().exists());
}

#[test]
fn replay_in_json_prints_records_on_stdout_and_the_summary_on_stderr() {
    let fixture = Fixture::new();
    let trace = fixture.root().join("trace.jsonl");
    write_trace(&trace, 5, 95.0);
    let path = fixture.config(FAST_RULE);
    let output = sysora_with(&path, &["replay", trace.to_str().unwrap(), "--format", "json"]);
    assert_eq!(output.status.code(), Some(0));
    let lines: Vec<serde_json::Value> =
        text(&output.stdout).lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    assert_ne!(lines.len(), 0);
    assert_eq!(lines[0]["record"], "finding");
    assert_eq!(lines[0]["rule"], "test.memory");
    assert_eq!(lines[0]["boot_id"], "boot-test");
    assert_eq!(lines[0]["seq"], 1);
    assert_eq!(lines[0]["resource"]["host.name"], "node-1");
    assert!(text(&output.stderr).contains("replayed 5 rounds"));
}

#[test]
fn replaying_the_same_trace_twice_prints_the_same_bytes() {
    let fixture = Fixture::new();
    let trace = fixture.root().join("trace.jsonl");
    write_trace(&trace, 8, 95.0);
    let path = fixture.config(FAST_RULE);
    let arguments = ["replay", trace.to_str().unwrap(), "--format", "json"];
    let first = sysora_with(&path, &arguments);
    let second = sysora_with(&path, &arguments);
    assert_eq!(first.stdout, second.stdout);
    assert_ne!(first.stdout.len(), 0);
}

#[test]
fn replay_of_a_calm_trace_reports_no_records() {
    let fixture = Fixture::new();
    let trace = fixture.root().join("trace.jsonl");
    write_trace(&trace, 3, 40.0);
    let path = fixture.config(FAST_RULE);
    let output = sysora_with(&path, &["replay", trace.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(0));
    assert!(text(&output.stdout).starts_with("no records"), "{}", text(&output.stdout));
}

#[test]
fn replay_and_trace_reject_a_missing_or_damaged_file() {
    let fixture = Fixture::new();
    let path = fixture.config("");
    let missing = fixture.root().join("absent.jsonl");
    for command in ["replay", "trace"] {
        let output = sysora_with(&path, &[command, missing.to_str().unwrap()]);
        assert_eq!(output.status.code(), Some(1));
        assert!(text(&output.stderr).contains("absent.jsonl"), "{}", text(&output.stderr));
    }
    let garbage = fixture.root().join("garbage.jsonl");
    fs::write(&garbage, "not json\n").unwrap();
    let output = sysora_with(&path, &["replay", garbage.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("line 1"), "{}", text(&output.stderr));
}

#[test]
fn trace_summarises_the_header_and_the_contents() {
    let fixture = Fixture::new();
    let trace = fixture.root().join("trace.jsonl");
    write_trace(&trace, 4, 50.0);
    let path = fixture.config("");
    let output = sysora_with(&path, &["trace", trace.to_str().unwrap()]);
    let stdout = text(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(stdout.contains("boot-test"), "{stdout}");
    assert!(stdout.contains("rounds         4 from 2023-11-14 22:13:20Z to 2023-11-14 22:13:50Z"));
    assert!(stdout.contains("series         1"), "{stdout}");
    assert!(stdout.contains("host.name = node-1"), "{stdout}");
    let json = sysora_with(&path, &["trace", trace.to_str().unwrap(), "--format", "json"]);
    let parsed: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(parsed["rounds"], 4);
    assert_eq!(parsed["values"], 4);
    assert_eq!(parsed["series"], 1);
    assert_eq!(parsed["interruptions"], 0);
    assert_eq!(parsed["truncated"], false);
    assert_eq!(parsed["header"]["boot_id"], "boot-test");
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

#[test]
fn init_without_a_terminal_refuses_and_says_how_to_continue() {
    let fixture = Fixture::new();
    let output = sysora_home(fixture.root(), &["init"]);
    assert_eq!(output.status.code(), Some(1));
    let message = text(&output.stderr);
    assert!(message.contains("needs a terminal"), "{message}");
    assert!(message.contains("--non-interactive"), "{message}");
}

#[test]
fn init_can_write_a_file_from_options_and_the_agent_accepts_it() {
    let fixture = Fixture::new();
    let path = fixture.root().join("made/sysora.toml");
    let records = fixture.records_path();
    let output = sysora_home(
        fixture.root(),
        &[
            "init",
            "--non-interactive",
            "--output",
            path.to_str().unwrap(),
            "--interval",
            "30s",
            "--collectors",
            "memory,cpu",
            "--sink",
            "both",
            "--sink-path",
            records.to_str().unwrap(),
            "--no-status",
            "--log-level",
            "warn",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), format!("Wrote {}\n", path.display()));
    let checked = sysora_with(&path, &["config", "check"]);
    assert_eq!(checked.status.code(), Some(0), "{}", text(&checked.stderr));
    let shown = Config::from_toml(&text(&sysora_with(&path, &["config", "show"]).stdout)).unwrap();
    assert_eq!(shown.agent.interval, Duration::from_secs(30));
    assert_eq!(shown.collectors.enabled.len(), 2);
    assert_eq!(shown.sinks.len(), 2);
    assert!(!shown.status.enabled);
    assert_eq!(shown.logging.level, "warn");
}

#[test]
fn init_prints_the_file_on_a_dry_run_and_writes_nothing() {
    let fixture = Fixture::new();
    let path = fixture.root().join("sysora.toml");
    let output = sysora_home(
        fixture.root(),
        &["init", "--non-interactive", "--dry-run", "--output", path.to_str().unwrap()],
    );
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(text(&output.stdout).starts_with("# Sysora configuration"));
    assert!(!path.exists());
}

#[test]
fn init_replaces_a_file_only_when_asked_and_keeps_a_backup() {
    let fixture = Fixture::new();
    let path = fixture.root().join("sysora.toml");
    fs::write(&path, "[agent]\ninterval = \"45s\"\n").unwrap();
    let arguments = ["init", "--non-interactive", "--output", path.to_str().unwrap()];
    let refused = sysora_home(fixture.root(), &arguments);
    assert_eq!(refused.status.code(), Some(1));
    assert!(text(&refused.stderr).contains("--force"), "{}", text(&refused.stderr));
    assert_eq!(fs::read_to_string(&path).unwrap(), "[agent]\ninterval = \"45s\"\n");

    let forced = sysora_home(fixture.root(), &[&arguments[..], &["--force"]].concat());
    assert_eq!(forced.status.code(), Some(0), "{}", text(&forced.stderr));
    assert!(text(&forced.stdout).contains("Kept the previous file as"));
    let backups: Vec<_> = fs::read_dir(fixture.root())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("sysora.toml.bak-"))
        .collect();
    assert_eq!(backups.len(), 1, "{backups:?}");
    assert_eq!(
        fs::read_to_string(fixture.root().join(&backups[0])).unwrap(),
        "[agent]\ninterval = \"45s\"\n"
    );
    assert_eq!(sysora_with(&path, &["config", "check"]).status.code(), Some(0));
}

#[test]
fn init_does_not_need_the_existing_configuration_to_be_valid() {
    let fixture = Fixture::new();
    let broken = fixture.root().join("broken.toml");
    fs::write(&broken, "[agent]\ninterval = \"0s\"\n").unwrap();
    let output = sysora_home(
        fixture.root(),
        &["--config", broken.to_str().unwrap(), "init", "--non-interactive", "--force"],
    );
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(sysora_with(&broken, &["config", "check"]).status.code(), Some(0));
}

#[test]
fn init_names_the_option_that_is_wrong() {
    let fixture = Fixture::new();
    let relative = sysora_home(
        fixture.root(),
        &["init", "--non-interactive", "--dry-run", "--status-path", "status.json"],
    );
    assert_eq!(relative.status.code(), Some(1));
    assert!(text(&relative.stderr).contains("--status-path must be an absolute path"));

    let contradiction =
        sysora_home(fixture.root(), &["init", "--no-status", "--status-path", "/x"]);
    assert_eq!(contradiction.status.code(), Some(2));

    let unknown = sysora_home(fixture.root(), &["init", "--collectors", "memory,gpu"]);
    assert_eq!(unknown.status.code(), Some(2));
    assert!(text(&unknown.stderr).contains("unknown collector `gpu`"));

    let orphan = sysora_home(fixture.root(), &["init", "--record-path", "/x"]);
    assert_eq!(orphan.status.code(), Some(2));
}

#[test]
fn a_file_in_the_user_directory_is_found_without_any_flag() {
    if rustix::process::geteuid().is_root() {
        return;
    }
    let fixture = Fixture::new();
    let made = sysora_home(fixture.root(), &["init", "--non-interactive", "--interval", "20s"]);
    assert_eq!(made.status.code(), Some(0), "{}", text(&made.stderr));
    let expected = fixture.root().join(".config/sysora/sysora.toml");
    assert!(expected.is_file());
    let shown = sysora_home(fixture.root(), &["config", "show"]);
    assert_eq!(shown.status.code(), Some(0), "{}", text(&shown.stderr));
    let config = Config::from_toml(&text(&shown.stdout)).unwrap();
    assert_eq!(config.agent.interval, Duration::from_secs(20));
    let checked = sysora_home(fixture.root(), &["config", "check"]);
    assert!(text(&checked.stdout).contains(&expected.display().to_string()));
}

#[cfg(not(feature = "intelligence"))]
#[test]
fn the_default_build_has_no_provider_commands() {
    let help = sysora(&["--help"]);
    let printed = text(&help.stdout);
    assert!(!printed.contains("provider"), "{printed}");
    assert!(!printed.contains("--providers"), "{printed}");
    let config = text(&sysora(&["config", "--help"]).stdout);
    assert!(!config.contains("provider") && !config.contains("agent"), "{config}");
    let refused = sysora(&["provider", "test"]);
    assert_eq!(refused.status.code(), Some(2));
}
