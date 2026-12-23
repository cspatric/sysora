#![cfg(feature = "harness")]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::Path;
use std::process::{Command, Output};

fn sysora(state: &Path, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sysora"))
        .env_clear()
        .env("HOME", state)
        .env("XDG_STATE_HOME", state)
        .env("XDG_CONFIG_HOME", state)
        .args(arguments)
        .output()
        .unwrap()
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

const POLICY: &str = r#"version = 1

[roles.operator]
ceiling = "write-host"
autonomy = "approve"

[[allow]]
id = "read-status"
roles = ["operator"]
tool = "status.read"
expires = 2099-01-01T00:00:00Z
unlisted_arguments = "allow"
"#;

#[test]
fn the_audit_commands_create_verify_and_show_a_chain() {
    let state = tempfile::tempdir().unwrap();
    let dir = state.path().join("audit");
    let dir_text = dir.to_str().unwrap();
    let init = sysora(state.path(), &["audit", "init", "--dir", dir_text]);
    assert!(init.status.success(), "{}", text(&init));
    let printed = text(&init);
    let key = printed
        .lines()
        .find_map(|line| line.strip_prefix("root key, shown once: "))
        .unwrap()
        .trim()
        .to_owned();
    let key_file = state.path().join("root.key");
    std::fs::write(&key_file, &key).unwrap();
    let verify = sysora(
        state.path(),
        &["audit", "verify", "--dir", dir_text, "--key-file", key_file.to_str().unwrap()],
    );
    assert!(verify.status.success(), "{}", text(&verify));
    assert!(text(&verify).contains("verified"));
    let show = sysora(state.path(), &["audit", "show", "--dir", dir_text, "--json"]);
    assert!(text(&show).contains("chain_started"), "{}", text(&show));
    let again = sysora(state.path(), &["audit", "init", "--dir", dir_text]);
    assert!(!again.status.success());
    let segment = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(Result::ok)
        .find(|entry| entry.file_name().to_string_lossy().starts_with("segment-"))
        .unwrap()
        .path();
    let mut bytes = std::fs::read(&segment).unwrap();
    bytes[40] ^= 1;
    std::fs::write(&segment, bytes).unwrap();
    let broken = sysora(
        state.path(),
        &["audit", "verify", "--dir", dir_text, "--key-file", key_file.to_str().unwrap()],
    );
    assert!(!broken.status.success());
}

#[test]
fn a_wrong_key_file_is_refused_without_echoing_it() {
    let state = tempfile::tempdir().unwrap();
    let dir = state.path().join("audit");
    sysora(state.path(), &["audit", "init", "--dir", dir.to_str().unwrap()]);
    let key_file = state.path().join("bad.key");
    std::fs::write(&key_file, "not-a-key-secret-value").unwrap();
    let verify = sysora(
        state.path(),
        &[
            "audit",
            "verify",
            "--dir",
            dir.to_str().unwrap(),
            "--key-file",
            key_file.to_str().unwrap(),
        ],
    );
    assert!(!verify.status.success());
    assert!(!text(&verify).contains("secret-value"));
}

#[test]
fn policy_check_summarises_a_valid_file_and_fails_on_an_invalid_one() {
    let state = tempfile::tempdir().unwrap();
    let good = state.path().join("good.toml");
    std::fs::write(&good, POLICY).unwrap();
    let checked = sysora(state.path(), &["policy", "check", good.to_str().unwrap()]);
    assert!(checked.status.success(), "{}", text(&checked));
    assert!(text(&checked).contains("read-status"));
    assert!(text(&checked).contains("permissions:"));
    let bad = state.path().join("bad.toml");
    std::fs::write(&bad, "version = 1\n[[allow]]\nid = \"x\"\ntool = \"a.b\"\nsurprise = true\n")
        .unwrap();
    let rejected = sysora(state.path(), &["policy", "check", bad.to_str().unwrap()]);
    assert!(!rejected.status.success());
    assert!(text(&rejected).contains("invalid"));
}

#[test]
fn policy_simulate_reports_the_decision_of_each_call() {
    let state = tempfile::tempdir().unwrap();
    let policy = state.path().join("policy.toml");
    std::fs::write(&policy, POLICY).unwrap();
    let calls = state.path().join("calls.json");
    std::fs::write(&calls, r#"[{"tool":"status.read"},{"tool":"incidents.list"}]"#).unwrap();
    let simulated = sysora(
        state.path(),
        &["policy", "simulate", policy.to_str().unwrap(), calls.to_str().unwrap()],
    );
    let printed = text(&simulated);
    assert!(simulated.status.success(), "{printed}");
    assert!(printed.contains("status.read: allow"), "{printed}");
    assert!(printed.contains("incidents.list: deny"), "{printed}");
}

#[test]
fn without_a_policy_file_nothing_is_in_force() {
    let state = tempfile::tempdir().unwrap();
    let shown = sysora(state.path(), &["policy", "show"]);
    assert!(!shown.status.success());
    assert!(text(&shown).contains("every request is denied"));
}

#[test]
fn the_action_catalog_lists_four_actions_and_no_cache_dropping() {
    let state = tempfile::tempdir().unwrap();
    let listed = sysora(state.path(), &["action", "list"]);
    let printed = text(&listed);
    for name in ["cgroup.memory_high", "cgroup.cpu_max", "cgroup.io_max", "process.terminate"] {
        assert!(printed.contains(name), "{printed}");
    }
    assert!(!printed.contains("drop_caches"));
}

#[test]
fn an_action_without_a_policy_is_refused_and_changes_nothing() {
    let state = tempfile::tempdir().unwrap();
    let executor = state.path().join("executor");
    let audit = executor.join("audit");
    let init = sysora(state.path(), &["audit", "init", "--dir", audit.to_str().unwrap()]);
    assert!(init.status.success(), "{}", text(&init));
    let params = r#"{"cgroup":"system.slice/app.service","bytes":52428800}"#;
    for command in ["dry-run", "apply"] {
        let run = sysora(
            state.path(),
            &[
                "action",
                command,
                "cgroup.memory_high",
                "--params",
                params,
                "--dir",
                executor.to_str().unwrap(),
            ],
        );
        assert!(!run.status.success(), "{}", text(&run));
        assert!(text(&run).contains("refused"), "{}", text(&run));
    }
}

#[test]
fn an_action_before_the_executor_has_a_chain_says_how_to_create_one() {
    let state = tempfile::tempdir().unwrap();
    let executor = state.path().join("executor");
    let run = sysora(
        state.path(),
        &[
            "action",
            "apply",
            "cgroup.memory_high",
            "--params",
            "{}",
            "--dir",
            executor.to_str().unwrap(),
        ],
    );
    assert!(!run.status.success());
    assert!(text(&run).contains("audit init"), "{}", text(&run));
}

#[test]
fn sessions_are_listed_shown_and_cancelled_from_another_process() {
    let state = tempfile::tempdir().unwrap();
    let sessions = state.path().join("sessions");
    let store = sysora_harness::SessionStore::new(&sessions).without_sync();
    let started = sysora_harness::Entry::Started {
        goal: "why is memory high".to_owned(),
        role: "operator".to_owned(),
        budget: sysora_harness::Budget::default(),
        at: sysora_telemetry::Timestamp::from_unix_millis(1_000),
    };
    drop(store.create("s-demo", &started).unwrap());
    let dir = sessions.to_str().unwrap();
    let listed = sysora(state.path(), &["session", "list", "--dir", dir]);
    assert!(text(&listed).contains("s-demo  running"), "{}", text(&listed));
    let shown = sysora(state.path(), &["session", "show", "s-demo", "--dir", dir]);
    assert!(text(&shown).contains("why is memory high"), "{}", text(&shown));
    let cancel = sysora(state.path(), &["session", "cancel", "s-demo", "--dir", dir]);
    assert!(cancel.status.success());
    assert!(store.cancel_requested("s-demo"));
    let missing = sysora(state.path(), &["session", "show", "s-none", "--dir", dir]);
    assert!(!missing.status.success());
}
