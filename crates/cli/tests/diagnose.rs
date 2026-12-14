#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
mod support;

use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use serde_json::Value;
use support::{Fixture, sysora_with, text};

#[test]
fn diagnose_reports_what_the_observers_saw_and_writes_nothing() {
    let fixture = Fixture::new();
    fixture.set_memory_used(95);
    let config = fixture.config("");

    let output = sysora_with(&config, &["diagnose", "--rounds", "4"]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let report = text(&output.stdout);
    assert!(report.starts_with("sysora diagnose: 4 rounds, 1s apart, "), "{report}");
    for expected in [
        "\nfindings active at the end (",
        "memory.high_usage",
        "\nopen incidents\n",
        "\nwhere the load is, as of the last round\n",
        "\nnot assessed\n",
        "\nobservers\n",
        "\nlimits\n",
    ] {
        assert!(report.contains(expected), "missing {expected:?} in\n{report}");
    }
    assert!(!fixture.records_path().exists());
    assert!(!fixture.status_path().exists());
}

#[test]
fn the_json_report_can_be_read_by_a_script() {
    let fixture = Fixture::new();
    fixture.set_memory_used(40);
    let config = fixture.config("");

    let output = sysora_with(&config, &["diagnose", "--rounds", "2", "--format", "json"]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let report: Value = serde_json::from_str(&text(&output.stdout)).unwrap();
    assert_eq!(report["run"]["completed_rounds"], 2);
    assert_eq!(report["run"]["interrupted"], false);
    assert_eq!(report["findings"].as_array().unwrap().len(), 0);
    assert_eq!(report["status"]["ticks"], 2);
    assert!(report["limits"].as_array().unwrap().len() >= 2);
}

#[test]
fn an_interrupt_stops_the_run_early_prints_what_was_collected_and_exits_130() {
    let fixture = Fixture::new();
    fixture.set_memory_used(40);
    let config = fixture.config("");

    let child = Command::new(env!("CARGO_BIN_EXE_sysora"))
        .arg("--config")
        .arg(&config)
        .args(["diagnose", "--rounds", "60"])
        .env_remove("SYSORA_CONFIG")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    thread::sleep(Duration::from_millis(2_500));
    let signalled = Command::new("kill").arg("-INT").arg(child.id().to_string()).status().unwrap();
    assert!(signalled.success());
    let output = child.wait_with_output().unwrap();

    assert_eq!(output.status.code(), Some(130), "{}", text(&output.stderr));
    let report = text(&output.stdout);
    assert!(report.starts_with("sysora diagnose: interrupted after "), "{report}");
    assert!(report.contains(" of 60 rounds, "), "{report}");
    assert!(report.contains("The run was interrupted after "), "{report}");
}

#[test]
fn rounds_and_interval_are_checked_before_anything_runs() {
    let fixture = Fixture::new();
    let config = fixture.config("");
    for arguments in [
        ["diagnose", "--rounds", "1"],
        ["diagnose", "--rounds", "5000"],
        ["diagnose", "--interval", "200ms"],
    ] {
        let output = sysora_with(&config, &arguments);
        assert_eq!(output.status.code(), Some(2), "{arguments:?}");
    }
}
