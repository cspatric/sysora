#![cfg(feature = "reasoner")]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::fmt::Write as _;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::thread;

use serde_json::{Value, json};
use sysora_cognition::{
    CASE_SCHEMA, CaseFile, CaseScope, Evidence, Fact, Hypothesis, Mechanism, StopReason,
    TABLE_VERSION,
};
use sysora_telemetry::Timestamp;

const KEY: &str = "sk-from-the-environment-0987654321";

fn sysora(home: &Path, providers: &Path, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sysora"))
        .arg("--providers")
        .arg(providers)
        .args(arguments)
        .env_remove("SYSORA_CONFIG")
        .env_remove("SYSORA_PROVIDERS")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_STATE_HOME")
        .env("HOME", home)
        .env("SYSORA_TEST_KEY", KEY)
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

fn code(output: &Output) -> i32 {
    output.status.code().unwrap()
}

fn case_file(dir: &Path, limitation: &str) -> PathBuf {
    let case = CaseFile {
        schema: CASE_SCHEMA,
        id: "incident-1".to_owned(),
        opened_at: Timestamp::from_unix_millis(5),
        trigger: "container".to_owned(),
        policy: "information_gain_per_cost".to_owned(),
        table_version: TABLE_VERSION,
        stop: Some(StopReason::Exhausted),
        leading: Mechanism::MemoryCgroupLimit,
        leading_belief: 0.62,
        hypotheses: vec![Hypothesis {
            mechanism: Mechanism::MemoryCgroupLimit,
            belief: 0.62,
            supporting: vec![Fact::CgroupMemoryNearLimit],
            contradicting: Vec::new(),
            falsifying: vec![Fact::CgroupMemoryEvents],
        }],
        evidence: vec![Evidence {
            probe: "cgroup_stats".to_owned(),
            fact: Fact::CgroupMemoryNearLimit,
            holds: true,
        }],
        probes: Vec::new(),
        cpu_micros: 1_200,
        wall_micros: 4_000,
        limitations: vec![limitation.to_owned()],
        scope: CaseScope::default(),
    };
    let path = dir.join("case.json");
    std::fs::write(&path, case.to_json().unwrap()).unwrap();
    path
}

fn read_request(stream: &mut std::net::TcpStream) -> String {
    let mut data = Vec::new();
    let mut chunk = vec![0_u8; 8192];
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

fn serve(answer: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let request = read_request(&mut stream);
            let body = if request.starts_with("POST") {
                answer.clone()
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
    format!("http://127.0.0.1:{port}/v1")
}

fn configure(home: &Path, providers: &Path, endpoint: &str) {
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
            "8192",
        ],
    );
    assert!(add.status.success(), "{}", text(&add));
    let role = sysora(
        home,
        providers,
        &["config", "agent", "set", "reasoner", "--provider", "local-openai"],
    );
    assert!(role.status.success(), "{}", text(&role));
}

fn audit(home: &Path, providers: &Path) -> PathBuf {
    let dir = home.join("audit");
    let init = sysora(home, providers, &["audit", "init", "--dir", dir.to_str().unwrap()]);
    assert!(init.status.success(), "{}", text(&init));
    dir
}

fn reason(home: &Path, providers: &Path, case: &Path, audit: &Path, extra: &[&str]) -> Output {
    let sessions = home.join("sessions");
    let mut arguments = vec![
        "reason",
        case.to_str().unwrap(),
        "--format",
        "json",
        "--audit-dir",
        audit.to_str().unwrap(),
        "--sessions-dir",
        sessions.to_str().unwrap(),
    ];
    arguments.extend_from_slice(extra);
    sysora(home, providers, &arguments)
}

#[test]
fn a_dry_run_shows_the_redacted_context_and_sends_and_writes_nothing() {
    let home = tempfile::tempdir().unwrap();
    let providers = home.path().join("providers.toml");
    let case =
        case_file(home.path(), "peer 192.0.2.7 mail ops@example.com password=hunter2hunter2");
    let output = sysora(home.path(), &providers, &["reason", case.to_str().unwrap(), "--dry-run"]);
    assert_eq!(code(&output), 0, "{}", text(&output));
    let shown = text(&output);
    assert!(shown.contains("nothing is sent"), "{shown}");
    assert!(shown.contains("case-data"), "{shown}");
    for secret in ["192.0.2.7", "ops@example.com", "hunter2"] {
        assert!(!shown.contains(secret), "{secret} leaked: {shown}");
    }
    assert!(!providers.exists());
    assert!(!home.path().join("audit").exists());
    let json = sysora(
        home.path(),
        &providers,
        &["reason", case.to_str().unwrap(), "--dry-run", "--format", "json"],
    );
    let value: Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(value["sends_nothing"], json!(true));
    assert_eq!(value["fits"], json!(true));
}

#[test]
fn a_dry_run_reports_the_limits_that_were_asked_for() {
    let home = tempfile::tempdir().unwrap();
    let providers = home.path().join("providers.toml");
    let case = case_file(home.path(), "none");
    let output = sysora(
        home.path(),
        &providers,
        &[
            "reason",
            case.to_str().unwrap(),
            "--dry-run",
            "--format",
            "json",
            "--max-steps",
            "4",
            "--max-probes",
            "3",
            "--wall-seconds",
            "30",
        ],
    );
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["steps"], json!(4));
    assert_eq!(value["max_probes"], json!(3));
    assert_eq!(value["wall_seconds"], json!(30));
    let refused = sysora(
        home.path(),
        &providers,
        &["reason", case.to_str().unwrap(), "--dry-run", "--max-steps", "0"],
    );
    assert_eq!(code(&refused), 1, "{}", text(&refused));
}

#[test]
fn without_a_provider_nothing_is_sent_and_the_command_fails_closed() {
    let home = tempfile::tempdir().unwrap();
    let providers = home.path().join("providers.toml");
    let case = case_file(home.path(), "none");
    let output = sysora(home.path(), &providers, &["reason", case.to_str().unwrap()]);
    assert_eq!(code(&output), 1, "{}", text(&output));
    assert!(text(&output).contains("nothing was sent"), "{}", text(&output));
}

#[test]
fn a_missing_case_file_or_an_unknown_incident_is_an_error() {
    let home = tempfile::tempdir().unwrap();
    let providers = home.path().join("providers.toml");
    let missing = sysora(home.path(), &providers, &["reason", "./nothing-here.json", "--dry-run"]);
    assert_eq!(code(&missing), 1);
    assert!(text(&missing).contains("is not a file"), "{}", text(&missing));
    let unknown = sysora(home.path(), &providers, &["reason", "incident-404", "--dry-run"]);
    assert_eq!(code(&unknown), 1);
    assert!(text(&unknown).contains("incident-404"), "{}", text(&unknown));
}

#[test]
fn an_unreachable_provider_ends_in_an_escalation_with_its_own_exit_code() {
    let home = tempfile::tempdir().unwrap();
    let providers = home.path().join("providers.toml");
    let closed = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        format!("http://127.0.0.1:{port}/v1")
    };
    configure(home.path(), &providers, &closed);
    let audit = audit(home.path(), &providers);
    let case = case_file(home.path(), "none");
    let output = reason(home.path(), &providers, &case, &audit, &["--no-probes"]);
    assert_eq!(code(&output), 3, "{}", text(&output));
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["status"], json!("escalated"));
    assert_eq!(value["verified"], json!(false));
    assert_eq!(value["escalation"]["reason"], json!("model_unreachable"));
    assert!(!text(&output).contains(KEY));
}

#[test]
fn a_checked_diagnosis_from_a_provider_exits_with_zero() {
    let home = tempfile::tempdir().unwrap();
    let providers = home.path().join("providers.toml");
    let proposal = json!({
        "schema": 1,
        "summary": "The control group sits at its memory limit.",
        "confidence": "high",
        "hypotheses": [{
            "mechanism": "memory_cgroup_limit",
            "belief": 0.7,
            "explanation": "memory use is at the limit of the group",
            "supporting": ["fact:cgroup_memory_near_limit"],
            "contradicting": [],
            "falsifiers": []
        }],
        "quotes": [{"evidence": "case:summary", "name": "leading_belief", "value": 0.62}],
        "unknowns": ["what grew the memory"],
        "not_examined": []
    });
    let action = json!({"tool": "finish", "arguments": {"answer": proposal.to_string()}});
    let completion = json!({
        "choices": [{"message": {"role": "assistant", "content": action.to_string()}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 400, "completion_tokens": 80}
    });
    configure(home.path(), &providers, &serve(completion.to_string()));
    let audit = audit(home.path(), &providers);
    let case = case_file(home.path(), "none");
    let output = reason(home.path(), &providers, &case, &audit, &["--no-probes"]);
    assert_eq!(code(&output), 0, "{}", text(&output));
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["status"], json!("verified"));
    assert_eq!(value["verified"], json!(true));
    assert_eq!(value["diagnosis"]["hypotheses"][0]["mechanism"], json!("memory_cgroup_limit"));
    assert_eq!(value["diagnosis"]["confidence"], json!("low"));
    assert_eq!(value["model"]["mode"], json!("json_prompted"));
    assert!(!text(&output).contains(KEY));
}

#[test]
fn a_provider_that_answers_nonsense_ends_in_an_escalation_not_a_diagnosis() {
    let home = tempfile::tempdir().unwrap();
    let providers = home.path().join("providers.toml");
    let completion = json!({
        "choices": [{"message": {"role": "assistant", "content": "I think it is the network."}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 400, "completion_tokens": 8}
    });
    configure(home.path(), &providers, &serve(completion.to_string()));
    let audit = audit(home.path(), &providers);
    let case = case_file(home.path(), "none");
    let output =
        reason(home.path(), &providers, &case, &audit, &["--no-probes", "--max-steps", "3"]);
    assert_eq!(code(&output), 3, "{}", text(&output));
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["status"], json!("escalated"));
    assert!(
        value["diagnosis"].is_null() || value["escalation"]["unverified_diagnosis"] == json!(false)
    );
}

fn lab_run(root: &Path, name: &str, mechanism: Option<&str>) -> PathBuf {
    let directory = root.join(name);
    std::fs::create_dir_all(&directory).unwrap();
    let series = [
        ("mem.total_bytes", "{}", 8_589_934_592.0),
        ("mem.available_bytes", "{}", 6_442_450_944.0),
        ("cpu.procs_running", "{}", 1.0),
        ("cpu.cores", "{}", 4.0),
        ("pressure.some_avg10", "{\"resource\":\"cpu\"}", 0.0),
        ("pressure.some_avg10", "{\"resource\":\"memory\"}", 0.5),
        ("pressure.some_avg10", "{\"resource\":\"io\"}", 0.0),
        ("cgroup.memory_current_bytes", "{\"cgroup\":\"app/svc\"}", 990_000_000.0),
        ("cgroup.memory_limit_bytes", "{\"cgroup\":\"app/svc\"}", 1_000_000_000.0),
        ("cgroup.memory_limit_hits_total", "{\"cgroup\":\"app/svc\"}", 12.0),
        ("cgroup.memory_oom_kills_total", "{\"cgroup\":\"app/svc\"}", 1.0),
        ("cgroup.pressure_some_avg10", "{\"cgroup\":\"app/svc\",\"resource\":\"memory\"}", 40.0),
    ];
    let mut trace = String::from("{\"trace\":\"header\",\"schema\":1}\n");
    for (id, (metric, labels, _)) in series.iter().enumerate() {
        let _ = writeln!(
            trace,
            "{{\"trace\":\"series\",\"id\":{id},\"metric\":\"{metric}\",\"labels\":{labels}}}"
        );
    }
    let values: Vec<String> =
        series.iter().enumerate().map(|(id, (_, _, value))| format!("[{id},{value}]")).collect();
    let _ =
        writeln!(trace, "{{\"trace\":\"tick\",\"at\":10000,\"values\":[{}]}}", values.join(","));
    std::fs::write(directory.join("trace.jsonl"), trace).unwrap();
    let mut timeline =
        String::from("schema = 1\n[tolerance]\nbefore_seconds = 5\nafter_seconds = 60\n");
    if let Some(mechanism) = mechanism {
        let _ = write!(
            timeline,
            "[[fault]]\nid = \"f1\"\nmechanism = \"{mechanism}\"\nonset = 8000\nend = 20000\n"
        );
    }
    std::fs::write(directory.join("timeline.toml"), timeline).unwrap();
    std::fs::write(
        directory.join("alerts.jsonl"),
        "{\"record\":\"finding\",\"at\":10000,\"rule\":\"r\",\"domain\":\"memory\",\"phase\":\"raised\",\"metric\":\"m\",\"labels\":{\"cgroup\":\"app/svc\"}}\n",
    )
    .unwrap();
    directory
}

#[test]
fn the_evaluation_scores_the_baselines_on_recordings_and_says_the_model_arm_was_not_run() {
    let home = tempfile::tempdir().unwrap();
    let providers = home.path().join("providers.toml");
    let runs = home.path().join("runs");
    lab_run(&runs, "run-a", Some("memory_pressure"));
    lab_run(&runs, "run-b", None);
    let output = sysora(home.path(), &providers, &["reason", "eval", runs.to_str().unwrap()]);
    assert_eq!(code(&output), 0, "{}", text(&output));
    let shown = text(&output);
    assert!(shown.contains("2 runs, 2 investigated, 0 skipped"), "{shown}");
    assert!(shown.contains("arm raw_case_dump"), "{shown}");
    assert!(shown.contains("arm cheapest_first"), "{shown}");
    assert!(shown.contains("not run") && shown.contains("--provider"), "{shown}");
    assert!(!shown.contains(runs.to_str().unwrap()), "{shown}");
    assert!(!providers.exists());
    let json = sysora(
        home.path(),
        &providers,
        &["reason", "eval", runs.to_str().unwrap(), "--format", "json"],
    );
    let value: Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(value["arms"][0]["name"], json!("raw_case_dump"));
    assert_eq!(value["arms"][0]["groups"]["observable_fault"]["correct"], json!(1));
    assert_eq!(value["arms"][0]["groups"]["control"]["cases"], json!(1));
    assert_eq!(value["arms"][2]["ran"], json!(false));
    assert_eq!(value["cases"], json!(2));
}

#[test]
fn the_model_arm_runs_through_a_configured_provider_when_one_is_named() {
    let home = tempfile::tempdir().unwrap();
    let providers = home.path().join("providers.toml");
    let proposal = json!({
        "schema": 1,
        "summary": "The control group sits at its memory limit and has hit it.",
        "confidence": "high",
        "hypotheses": [{
            "mechanism": "memory_cgroup_limit",
            "belief": 0.7,
            "explanation": "memory use is at the limit of the group",
            "supporting": ["fact:cgroup_memory_near_limit"],
            "contradicting": [],
            "falsifiers": [{"probe": "cgroup_stats", "target": "cgroup", "fact": "cgroup_memory_events"}]
        }],
        "quotes": [],
        "unknowns": ["what grew the memory"],
        "not_examined": []
    });
    let action = json!({"tool": "finish", "arguments": {"answer": proposal.to_string()}});
    let completion = json!({
        "choices": [{"message": {"role": "assistant", "content": action.to_string()}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 400, "completion_tokens": 80}
    });
    configure(home.path(), &providers, &serve(completion.to_string()));
    let runs = home.path().join("runs");
    lab_run(&runs, "run-a", Some("memory_pressure"));
    let output = sysora(
        home.path(),
        &providers,
        &[
            "reason",
            "eval",
            runs.to_str().unwrap(),
            "--provider",
            "local-openai",
            "--format",
            "json",
        ],
    );
    assert_eq!(code(&output), 0, "{}", text(&output));
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    let model = &value["arms"][2];
    assert_eq!(model["name"], json!("reasoner"));
    assert_eq!(model["ran"], json!(true));
    assert_eq!(model["results"][0]["run"], json!("run-a"));
    assert_eq!(model["results"][0]["verdict"], json!("correct"));
    assert_eq!(model["results"][0]["escalated"], json!(false));
    assert!(!text(&output).contains(KEY));
}

#[test]
fn an_evaluation_with_a_provider_that_is_not_configured_sends_nothing_and_fails() {
    let home = tempfile::tempdir().unwrap();
    let providers = home.path().join("providers.toml");
    let runs = home.path().join("runs");
    lab_run(&runs, "run-a", Some("memory_pressure"));
    let output = sysora(
        home.path(),
        &providers,
        &["reason", "eval", runs.to_str().unwrap(), "--provider", "nowhere"],
    );
    assert_eq!(code(&output), 1, "{}", text(&output));
    assert!(text(&output).contains("nowhere"), "{}", text(&output));
}

#[test]
fn an_evaluation_without_runs_or_with_a_bad_key_is_an_error() {
    let home = tempfile::tempdir().unwrap();
    let providers = home.path().join("providers.toml");
    let empty = home.path().join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let none = sysora(home.path(), &providers, &["reason", "eval", empty.to_str().unwrap()]);
    assert_eq!(code(&none), 1, "{}", text(&none));
    assert!(text(&none).contains("no Lab run"), "{}", text(&none));
    let runs = home.path().join("runs");
    lab_run(&runs, "run-a", None);
    let key = home.path().join("key.toml");
    std::fs::write(&key, "schema = 9\n").unwrap();
    let bad = sysora(
        home.path(),
        &providers,
        &["reason", "eval", runs.to_str().unwrap(), "--key", key.to_str().unwrap()],
    );
    assert_eq!(code(&bad), 1, "{}", text(&bad));
}

#[test]
fn the_reason_command_still_needs_a_case_and_the_trajectory_options_need_each_other() {
    let home = tempfile::tempdir().unwrap();
    let providers = home.path().join("providers.toml");
    let nothing = sysora(home.path(), &providers, &["reason"]);
    assert_eq!(code(&nothing), 2, "{}", text(&nothing));
    let case = case_file(home.path(), "none");
    let no_source = sysora(
        home.path(),
        &providers,
        &["reason", case.to_str().unwrap(), "--export-trajectory", "out.jsonl"],
    );
    assert_eq!(code(&no_source), 2, "{}", text(&no_source));
    let no_export = sysora(
        home.path(),
        &providers,
        &["reason", case.to_str().unwrap(), "--trajectory-terms", "operator-own"],
    );
    assert_eq!(code(&no_export), 2, "{}", text(&no_export));
}

#[test]
fn a_session_can_be_exported_as_a_redacted_trajectory_record() {
    let home = tempfile::tempdir().unwrap();
    let providers = home.path().join("providers.toml");
    let proposal = json!({
        "schema": 1,
        "summary": "The control group sits at its memory limit.",
        "confidence": "high",
        "hypotheses": [{
            "mechanism": "memory_cgroup_limit",
            "belief": 0.7,
            "explanation": "memory use is at the limit of the group",
            "supporting": ["fact:cgroup_memory_near_limit"],
            "contradicting": [],
            "falsifiers": []
        }],
        "quotes": [{"evidence": "case:summary", "name": "leading_belief", "value": 0.62}],
        "unknowns": ["what grew the memory"],
        "not_examined": []
    });
    let action = json!({"tool": "finish", "arguments": {"answer": proposal.to_string()}});
    let completion = json!({
        "choices": [{"message": {"role": "assistant", "content": action.to_string()}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 400, "completion_tokens": 80}
    });
    configure(home.path(), &providers, &serve(completion.to_string()));
    let audit = audit(home.path(), &providers);
    let case = case_file(home.path(), "peer 192.0.2.7 mail ops@example.com");
    let file = home.path().join("trajectories.jsonl");
    let output = reason(
        home.path(),
        &providers,
        &case,
        &audit,
        &[
            "--no-probes",
            "--export-trajectory",
            file.to_str().unwrap(),
            "--trajectory-source",
            "synthetic",
            "--trajectory-terms",
            "operator-own",
        ],
    );
    assert_eq!(code(&output), 0, "{}", text(&output));
    let written = std::fs::read_to_string(&file).unwrap();
    assert_eq!(written.lines().count(), 1);
    let record: Value = serde_json::from_str(written.trim_end()).unwrap();
    assert_eq!(record["identity"]["role"], json!("reasoner"));
    assert_eq!(record["outcomes"]["verified"], json!(true));
    assert_eq!(record["outcomes"]["verifier_verdict"], json!("accept"));
    assert_eq!(record["provenance"]["producer"]["terms"], json!("operator-own"));
    assert_eq!(record["provenance"]["incident"]["source"], json!("synthetic"));
    assert_eq!(record["redaction"]["applied"], json!(true));
    for secret in [KEY, "192.0.2.7", "ops@example.com"] {
        assert!(!written.contains(secret), "{secret} reached the trajectory");
    }
    let mode =
        std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&file).unwrap().permissions());
    assert_eq!(mode & 0o777, 0o600);
}
