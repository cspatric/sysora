#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
mod support;

use std::path::{Path, PathBuf};

use serde_json::Value;
use support::{Fixture, sysora_with, text};
use sysora_agent::{Agent, Config};
use sysora_telemetry::Timestamp;

const COOLDOWN: &str = "[observers.incidents]\ncooldown = \"30s\"\n";

fn at(round: u64) -> Timestamp {
    Timestamp::from_unix_millis(1_700_000_000_000 + round * 10_000)
}

fn recorded_history() -> (Fixture, PathBuf) {
    let fixture = Fixture::new();
    let path = fixture.config(COOLDOWN);
    let config = Config::load(&path).unwrap();
    let mut agent = Agent::new(config).unwrap();
    fixture.set_memory_used(95);
    for round in 0..6 {
        agent.tick(at(round));
    }
    fixture.set_memory_used(40);
    for round in 6..26 {
        agent.tick(at(round));
    }
    (fixture, path)
}

fn only_id(config: &Path) -> String {
    let output = sysora_with(config, &["incidents", "--all", "--format", "json"]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let rows: Value = serde_json::from_str(&text(&output.stdout)).unwrap();
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    rows[0]["id"].as_str().unwrap().to_owned()
}

#[test]
fn a_recovered_host_has_no_open_incidents_but_keeps_the_history() {
    let (_fixture, config) = recorded_history();

    let open = sysora_with(&config, &["incidents"]);
    assert_eq!(open.status.code(), Some(0), "{}", text(&open.stderr));
    assert_eq!(text(&open.stdout), "No open incidents.\n");

    let all = sysora_with(&config, &["incidents", "--all"]);
    assert_eq!(all.status.code(), Some(0), "{}", text(&all.stderr));
    let listing = text(&all.stdout);
    let lines: Vec<&str> = listing.lines().collect();
    assert_eq!(lines.len(), 2, "{listing}");
    assert!(lines[0].starts_with("ID"), "{listing}");
    assert!(lines[1].starts_with("memory-"), "{listing}");
    assert!(lines[1].contains("resolved"), "{listing}");
}

#[test]
fn one_incident_is_shown_with_its_timeline_and_the_evidence_that_raised_it() {
    let (_fixture, config) = recorded_history();
    let id = only_id(&config);

    let shown = sysora_with(&config, &["incidents", &id]);
    assert_eq!(shown.status.code(), Some(0), "{}", text(&shown.stderr));
    let detail = text(&shown.stdout);
    assert!(detail.starts_with(&format!("incident {id}\n")), "{detail}");
    for expected in ["\nmembers\n", "\ntimeline\n", "\nevidence\n", "memory.high_usage"] {
        assert!(detail.contains(expected), "missing {expected:?} in\n{detail}");
    }
    assert_eq!(text(&shown.stderr), "");

    let as_json = sysora_with(&config, &["incidents", &id, "--format", "json"]);
    let parsed: Value = serde_json::from_str(&text(&as_json.stdout)).unwrap();
    assert_eq!(parsed["incident"]["id"], id.as_str());
    assert_ne!(parsed["timeline"].as_array().unwrap().len(), 0);
    assert_ne!(parsed["findings"].as_array().unwrap().len(), 0);
}

#[test]
fn an_unknown_id_and_a_missing_records_file_are_errors_that_say_what_to_do() {
    let (fixture, config) = recorded_history();

    let unknown = sysora_with(&config, &["incidents", "memory-1"]);
    assert_eq!(unknown.status.code(), Some(1));
    let error = text(&unknown.stderr);
    assert!(error.contains("no incident has the id memory-1"), "{error}");
    assert!(error.contains("sysora incidents --all"), "{error}");

    let missing = fixture.root().join("absent.jsonl");
    let output = sysora_with(&config, &["incidents", "--records", missing.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    let error = text(&output.stderr);
    assert!(error.contains(&format!("cannot read {}", missing.display())), "{error}");
}

#[test]
fn contradictory_options_are_usage_errors() {
    let fixture = Fixture::new();
    let config = fixture.config("");
    let output = sysora_with(&config, &["incidents", "--all", "--since", "1h"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(text(&output.stderr).contains("cannot be used with"), "{}", text(&output.stderr));
}

#[test]
fn a_host_that_never_ran_the_agent_gets_a_note_instead_of_a_false_all_clear() {
    let fixture = Fixture::new();
    let config = fixture.config("");
    let output = sysora_with(&config, &["incidents"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(text(&output.stdout), "No open incidents.\n");
    let note = text(&output.stderr);
    assert!(note.contains("nothing to read incidents from"), "{note}");
}
