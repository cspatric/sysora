#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
mod support;

use std::fs::{self, File, OpenOptions};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::Value;
use support::{Fixture, terminate, wait_for_exit, wait_until};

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
fn records_reach_stdout_while_the_agent_runs() {
    let fixture = Fixture::new();
    fixture.set_memory_used(95);
    let config = fixture.config(&format!("[[sinks]]\nkind = \"stdout\"\n{FAST_RULE}"));
    let records = fixture.root().join("stdout.jsonl");
    let mut agent = Command::new(env!("CARGO_BIN_EXE_sysora"))
        .arg("--config")
        .arg(&config)
        .arg("run")
        .env_remove("SYSORA_CONFIG")
        .stdout(Stdio::from(File::create(&records).unwrap()))
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let delivered = wait_until(Duration::from_secs(30), || {
        fs::read_to_string(&records)
            .is_ok_and(|text| text.lines().any(|line| serde_json::from_str::<Value>(line).is_ok()))
    });
    terminate(&agent);
    let stopped = wait_for_exit(&mut agent, Duration::from_secs(20));
    assert!(delivered, "the stdout sink wrote nothing while the agent ran");
    assert!(stopped.is_some_and(|status| status.success()));
}

#[test]
fn threads_other_than_the_main_one_can_log_to_stderr() {
    let fixture = Fixture::new();
    fixture.set_memory_used(95);
    let config = fixture.config(&format!("[[sinks]]\nkind = \"stdout\"\n{FAST_RULE}"));
    let log = fixture.root().join("stderr.log");
    let full = OpenOptions::new().write(true).open("/dev/full").unwrap();
    let mut agent = Command::new(env!("CARGO_BIN_EXE_sysora"))
        .arg("--config")
        .arg(&config)
        .arg("run")
        .env_remove("SYSORA_CONFIG")
        .stdout(Stdio::from(full))
        .stderr(Stdio::from(File::create(&log).unwrap()))
        .spawn()
        .unwrap();
    let logged = wait_until(Duration::from_secs(30), || {
        fs::read_to_string(&log).is_ok_and(|text| text.contains("the sink is failing"))
    });
    terminate(&agent);
    let stopped = wait_for_exit(&mut agent, Duration::from_secs(20));
    assert!(logged, "{}", fs::read_to_string(&log).unwrap_or_default());
    assert!(stopped.is_some_and(|status| status.success()));
}
