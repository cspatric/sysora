#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
mod support;

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use support::{Fixture, has_exited, sysora_at, text, wait_until};
use sysora_agent::{Agent, Config, StatusFile};
use sysora_telemetry::Timestamp;

const PATIENCE: Duration = Duration::from_secs(20);

struct Cleanup {
    status: PathBuf,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        let Ok(report) = StatusFile::new(&self.status).read() else {
            return;
        };
        if let (true, Some(pid)) = (report.running, report.pid) {
            let _ = Command::new("kill").arg("-TERM").arg(pid.to_string()).status();
        }
    }
}

fn first_number(text: &str) -> u32 {
    text.split(|character: char| !character.is_ascii_digit())
        .find_map(|word| word.parse().ok())
        .unwrap()
}

#[test]
fn the_agent_starts_in_the_background_reports_and_stops_on_request() {
    let fixture = Fixture::new();
    fixture.set_memory_used(40);
    let config = fixture.config("");
    let home = fixture.root().join("home");
    let _cleanup = Cleanup { status: fixture.status_path() };

    let started = sysora_at(&home, &config, &["agent", "start"]);
    assert_eq!(started.status.code(), Some(0), "{}", text(&started.stderr));
    let said = text(&started.stdout);
    assert!(said.starts_with("Started the agent (pid "), "{said}");
    let pid = first_number(&said);
    assert!(said.contains("agent.log"), "{said}");

    let report = StatusFile::new(fixture.status_path()).read().unwrap();
    assert!(report.running);
    assert_eq!(report.pid, Some(pid));
    assert!(!has_exited(pid));
    let log = home.join(".local/state/sysora/agent.log");
    assert!(log.is_file(), "{}", log.display());

    let status = sysora_at(&home, &config, &["status"]);
    assert_eq!(status.status.code(), Some(0));
    assert!(text(&status.stdout).contains("running, updated"), "{}", text(&status.stdout));

    let again = sysora_at(&home, &config, &["agent", "start"]);
    assert_eq!(again.status.code(), Some(1));
    let refused = text(&again.stderr);
    assert!(refused.contains(&format!("already running (pid {pid})")), "{refused}");

    let stopped = sysora_at(&home, &config, &["stop"]);
    assert_eq!(stopped.status.code(), Some(0), "{}", text(&stopped.stderr));
    assert_eq!(text(&stopped.stdout).trim(), format!("Stopped the agent (pid {pid})."));
    assert!(wait_until(PATIENCE, || has_exited(pid)));
    let report = StatusFile::new(fixture.status_path()).read().unwrap();
    assert!(!report.running);

    let nothing = sysora_at(&home, &config, &["agent", "stop"]);
    assert_eq!(nothing.status.code(), Some(0));
    assert!(
        text(&nothing.stdout).starts_with("The agent is not running"),
        "{}",
        text(&nothing.stdout)
    );
}

#[test]
fn a_stopped_agent_can_be_started_again() {
    let fixture = Fixture::new();
    fixture.set_memory_used(40);
    let config = fixture.config("");
    let home = fixture.root().join("home");
    let _cleanup = Cleanup { status: fixture.status_path() };

    let first = sysora_at(&home, &config, &["agent", "start"]);
    assert_eq!(first.status.code(), Some(0), "{}", text(&first.stderr));
    let first_pid = first_number(&text(&first.stdout));
    assert_eq!(sysora_at(&home, &config, &["stop"]).status.code(), Some(0));
    assert!(wait_until(PATIENCE, || has_exited(first_pid)));

    let second = sysora_at(&home, &config, &["agent", "start"]);
    assert_eq!(second.status.code(), Some(0), "{}", text(&second.stderr));
    let second_pid = first_number(&text(&second.stdout));
    assert_ne!(first_pid, second_pid);
    assert_eq!(sysora_at(&home, &config, &["stop"]).status.code(), Some(0));
    assert!(wait_until(PATIENCE, || has_exited(second_pid)));
}

#[test]
fn stop_never_signals_a_process_that_is_not_the_agent() {
    let fixture = Fixture::new();
    fixture.set_memory_used(40);
    let config_path = fixture.config("");
    let config = Config::load(&config_path).unwrap();
    let mut agent = Agent::new(config).unwrap();
    agent.tick(Timestamp::now());
    let report = StatusFile::new(fixture.status_path()).read().unwrap();
    assert_eq!(report.pid, Some(std::process::id()));
    assert!(report.running);

    let home = fixture.root().join("home");
    let output = sysora_at(&home, &config_path, &["stop"]);
    assert_eq!(output.status.code(), Some(1));
    let error = text(&output.stderr);
    assert!(error.contains("cannot tell whether the agent"), "{error}");
    assert!(error.contains("not `sysora`"), "{error}");
    assert!(!has_exited(std::process::id()));
}

#[test]
fn an_agent_that_cannot_start_shows_the_end_of_its_log() {
    let fixture = Fixture::new();
    fixture.set_memory_used(40);
    let blocker = fixture.root().join("blocker");
    fs::write(&blocker, "a file, not a directory").unwrap();
    let extra =
        format!("[[sinks]]\nkind = \"file\"\npath = \"{}/records.jsonl\"\n", blocker.display());
    let config = fixture.config(&extra);
    let home = fixture.root().join("home");
    let _cleanup = Cleanup { status: fixture.status_path() };

    let output = sysora_at(&home, &config, &["agent", "start"]);
    assert_eq!(output.status.code(), Some(1), "{}", text(&output.stdout));
    let error = text(&output.stderr);
    assert!(error.contains("the agent exited right after it started"), "{error}");
    assert!(error.contains("the end of "), "{error}");
    assert!(error.contains("agent.log"), "{error}");
}

#[test]
fn stopping_with_no_agent_and_no_status_file_is_not_an_error() {
    let fixture = Fixture::new();
    let config = fixture.config("");
    let home = fixture.root().join("home");
    let output = sysora_at(&home, &config, &["stop"]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(text(&output.stdout).contains("no agent to stop here"), "{}", text(&output.stdout));
}

#[test]
fn nothing_is_started_or_stopped_when_the_status_file_is_turned_off() {
    let fixture = Fixture::new();
    let config = fixture.root().join("off.toml");
    fs::write(&config, "[status]\nenabled = false\n\n[models]\nenabled = false\n").unwrap();
    let home = fixture.root().join("home");

    let started = sysora_at(&home, &config, &["agent", "start"]);
    assert_eq!(started.status.code(), Some(1), "{}", text(&started.stdout));
    let refused = text(&started.stderr);
    assert!(refused.contains("the status file is turned off"), "{refused}");
    assert!(refused.contains("[status]"), "{refused}");
    assert_eq!(text(&started.stdout), "");
    assert!(!home.join(".local/state/sysora/agent.log").exists());

    let stopped = sysora_at(&home, &config, &["stop"]);
    assert_eq!(stopped.status.code(), Some(1));
    let error = text(&stopped.stderr);
    assert!(error.contains("a running agent cannot be found"), "{error}");
    assert!(error.contains("service manager"), "{error}");
}

#[test]
fn a_status_file_that_cannot_be_written_stops_the_start_and_nothing_runs() {
    let fixture = Fixture::new();
    let link = fixture.root().join("link");
    std::os::unix::fs::symlink(fixture.root().join("nowhere"), &link).unwrap();
    let config = fixture.root().join("blocked.toml");
    let settings = format!(
        "[status]\npath = \"{}/status.json\"\n\n[models]\nenabled = false\n",
        link.display()
    );
    fs::write(&config, settings).unwrap();
    let home = fixture.root().join("home");

    let started = sysora_at(&home, &config, &["agent", "start"]);
    assert_eq!(started.status.code(), Some(1), "{}", text(&started.stdout));
    let refused = text(&started.stderr);
    assert!(refused.contains("cannot write the status file"), "{refused}");
    assert!(refused.contains("sysora init"), "{refused}");
    assert_eq!(text(&started.stdout), "");
    assert!(!home.join(".local/state/sysora/agent.log").exists());
}
