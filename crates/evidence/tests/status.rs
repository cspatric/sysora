#![allow(clippy::unwrap_used, clippy::panic, clippy::cast_possible_truncation)]

mod common;

use serde_json::json;
use sysora_tool::{Capability, ToolError};

use common::{full_grant, grant, incident, registry, report, run, write_status};

#[test]
fn status_read_reports_liveness_and_open_incidents() {
    let directory = tempfile::tempdir().unwrap();
    let status = directory.path().join("status.json");
    let incidents = vec![incident("memory-1", 50, None), incident("memory-2", 40, Some(60))];
    write_status(&status, &report(true, 95, incidents));
    let registry = registry(None, &status);
    let output = run(&registry, "status.read", json!({}), full_grant()).unwrap();
    assert_eq!(output.value["liveness"], "alive");
    assert_eq!(output.value["running"], true);
    assert_eq!(output.value["ticks"], 7);
    assert_eq!(output.value["open_incidents"], 1);
    assert_eq!(output.value["updated_at_unix_ms"], 95_000);
    assert_eq!(output.evidence.len(), 1);
}

#[test]
fn a_status_file_that_stopped_being_written_reads_as_stale() {
    let directory = tempfile::tempdir().unwrap();
    let status = directory.path().join("status.json");
    write_status(&status, &report(true, 10, Vec::new()));
    let registry = registry(None, &status);
    let output = run(&registry, "status.read", json!({}), full_grant()).unwrap();
    assert_eq!(output.value["liveness"], "stale");
}

#[test]
fn a_status_file_of_an_agent_that_stopped_reads_as_stopped() {
    let directory = tempfile::tempdir().unwrap();
    let status = directory.path().join("status.json");
    write_status(&status, &report(false, 95, Vec::new()));
    let registry = registry(None, &status);
    let output = run(&registry, "status.read", json!({}), full_grant()).unwrap();
    assert_eq!(output.value["liveness"], "stopped");
}

#[test]
fn a_missing_status_file_is_a_failure_and_not_an_empty_answer() {
    let directory = tempfile::tempdir().unwrap();
    let registry = registry(None, &directory.path().join("absent.json"));
    let error = run(&registry, "status.read", json!({}), full_grant()).unwrap_err();
    assert!(matches!(error, ToolError::Failed(_)));
}

#[test]
fn a_damaged_status_file_is_a_failure_that_does_not_echo_its_content() {
    let directory = tempfile::tempdir().unwrap();
    let status = directory.path().join("status.json");
    std::fs::write(&status, "{\"secret-token-123\": ").unwrap();
    let registry = registry(None, &status);
    let error = run(&registry, "status.read", json!({}), full_grant()).unwrap_err();
    assert!(!format!("{error:?}").contains("secret-token-123"));
    assert!(matches!(error, ToolError::Failed(_)));
}

#[test]
fn without_the_capability_the_call_is_refused_before_the_file_is_read() {
    let directory = tempfile::tempdir().unwrap();
    let registry = registry(None, &directory.path().join("absent.json"));
    let error = run(&registry, "status.read", json!({}), grant(Vec::new())).unwrap_err();
    assert!(matches!(error, ToolError::Denied(_)));
}

#[test]
fn arguments_that_the_schema_does_not_list_are_refused() {
    let directory = tempfile::tempdir().unwrap();
    let status = directory.path().join("status.json");
    write_status(&status, &report(true, 95, Vec::new()));
    let registry = registry(None, &status);
    let error =
        run(&registry, "status.read", json!({ "path": "/etc/shadow" }), full_grant()).unwrap_err();
    assert!(matches!(error, ToolError::Denied(_)));
}

#[test]
fn incidents_list_orders_newest_first_and_leaves_out_finding_text() {
    let directory = tempfile::tempdir().unwrap();
    let status = directory.path().join("status.json");
    let incidents = vec![
        incident("memory-1", 10, Some(20)),
        incident("memory-3", 30, None),
        incident("memory-2", 20, None),
    ];
    write_status(&status, &report(true, 95, incidents));
    let registry = registry(None, &status);
    let output = run(&registry, "incidents.list", json!({}), full_grant()).unwrap();
    assert_eq!(output.value["total"], 3);
    let listed: Vec<_> = output.value["incidents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(listed, ["memory-3", "memory-2", "memory-1"]);
    assert_eq!(output.value["incidents"][0]["domain"], "memory");
    assert_eq!(output.value["incidents"][0]["peak_severity"], "critical");
    assert_eq!(output.value["incidents"][2]["resolved"], true);
    assert_eq!(output.evidence.len(), 3);
}

#[test]
fn incidents_list_filters_and_limits() {
    let directory = tempfile::tempdir().unwrap();
    let status = directory.path().join("status.json");
    let incidents: Vec<_> = (0..10)
        .map(|index| incident(&format!("memory-{index}"), index, (index % 2 == 0).then_some(99)))
        .collect();
    write_status(&status, &report(true, 95, incidents));
    let registry = registry(None, &status);
    let open =
        run(&registry, "incidents.list", json!({ "open_only": true }), full_grant()).unwrap();
    assert_eq!(open.value["total"], 5);
    let limited = run(&registry, "incidents.list", json!({ "limit": 2 }), full_grant()).unwrap();
    assert_eq!(limited.value["total"], 10);
    assert_eq!(limited.value["incidents"].as_array().unwrap().len(), 2);
    assert_eq!(limited.evidence.len(), 2);
}

#[test]
fn incidents_list_refuses_a_limit_above_the_bound() {
    let directory = tempfile::tempdir().unwrap();
    let status = directory.path().join("status.json");
    write_status(&status, &report(true, 95, Vec::new()));
    let registry = registry(None, &status);
    let error = run(&registry, "incidents.list", json!({ "limit": 51 }), full_grant()).unwrap_err();
    assert!(matches!(error, ToolError::Denied(_)));
    let error = run(&registry, "incidents.list", json!({ "limit": 0 }), full_grant()).unwrap_err();
    assert!(matches!(error, ToolError::Denied(_)));
}

#[test]
fn incidents_list_stays_within_its_output_bound_at_the_largest_limit() {
    let directory = tempfile::tempdir().unwrap();
    let status = directory.path().join("status.json");
    let incidents: Vec<_> =
        (0..200).map(|index| incident(&format!("memory-{index:0>80}"), index, None)).collect();
    write_status(&status, &report(true, 95, incidents));
    let registry = registry(None, &status);
    let output = run(&registry, "incidents.list", json!({ "limit": 50 }), full_grant()).unwrap();
    assert_eq!(output.value["incidents"].as_array().unwrap().len(), 50);
    assert!(serde_json::to_vec(&output.value).unwrap().len() <= 16 * 1024);
}

#[test]
fn only_the_status_capability_is_needed_for_the_incidents_tool() {
    let directory = tempfile::tempdir().unwrap();
    let status = directory.path().join("status.json");
    write_status(&status, &report(true, 95, Vec::new()));
    let registry = registry(None, &status);
    let output =
        run(&registry, "incidents.list", json!({}), grant(vec![Capability::any("status.read")]))
            .unwrap();
    assert_eq!(output.value["total"], 0);
}
