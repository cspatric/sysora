#![allow(clippy::unwrap_used, clippy::panic, clippy::cast_possible_truncation)]

mod common;

use serde_json::json;
use sysora_telemetry::Labels;
use sysora_tool::{CancelToken, Capability, Refusal, Scope, ToolError};

use common::{
    full_grant, grant, labels, refusal, registry, report, run, run_with, write_status, write_trace,
};

fn plain(values: &[f64]) -> Vec<Vec<(f64, Labels)>> {
    values.iter().map(|value| vec![(*value, Labels::new())]).collect()
}

fn fixture(values: &[f64]) -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let directory = tempfile::tempdir().unwrap();
    let trace = directory.path().join("trace.jsonl");
    let status = directory.path().join("status.json");
    write_trace(&trace, &plain(values));
    write_status(&status, &report(true, 95, Vec::new()));
    (directory, trace, status)
}

#[test]
fn the_summary_matches_the_values_in_the_trace() {
    let (_directory, trace, status) = fixture(&[10.0, 20.0, 30.0, 40.0]);
    let registry = registry(Some(&trace), &status);
    let output =
        run(&registry, "evidence.series", json!({ "series": "mem.used_percent" }), full_grant())
            .unwrap();
    assert_eq!(output.value["points"], 4);
    assert_eq!(output.value["min"], 10.0);
    assert_eq!(output.value["max"], 40.0);
    assert_eq!(output.value["mean"], 25.0);
    assert_eq!(output.value["last"], 40.0);
    assert_eq!(output.value["first_at_unix_ms"], 10_000);
    assert_eq!(output.value["last_at_unix_ms"], 40_000);
    assert_eq!(output.value["trace_truncated"], false);
    assert_eq!(output.value["scan_limited"], false);
    assert_eq!(output.evidence.len(), 1);
}

#[test]
fn last_points_keeps_only_the_newest_values() {
    let (_directory, trace, status) = fixture(&[1.0, 2.0, 3.0, 4.0, 5.0]);
    let registry = registry(Some(&trace), &status);
    let output = run(
        &registry,
        "evidence.series",
        json!({ "series": "mem.used_percent", "last_points": 2 }),
        full_grant(),
    )
    .unwrap();
    assert_eq!(output.value["points"], 2);
    assert_eq!(output.value["min"], 4.0);
    assert_eq!(output.value["first_at_unix_ms"], 40_000);
}

#[test]
fn a_metric_that_is_not_in_the_trace_gives_zero_points_and_no_statistics() {
    let (_directory, trace, status) = fixture(&[1.0]);
    let registry = registry(Some(&trace), &status);
    let grant = grant(vec![Capability::new("series.read", Scope::names(&["cpu.used_percent"]))]);
    let output =
        run(&registry, "evidence.series", json!({ "series": "cpu.used_percent" }), grant).unwrap();
    assert_eq!(output.value["points"], 0);
    assert!(output.value.get("mean").is_none());
    assert!(output.value.get("last").is_none());
}

#[test]
fn label_sets_are_counted_and_merged() {
    let directory = tempfile::tempdir().unwrap();
    let trace = directory.path().join("trace.jsonl");
    let status = directory.path().join("status.json");
    write_trace(
        &trace,
        &[
            vec![(1.0, labels("sda")), (3.0, labels("sdb"))],
            vec![(2.0, labels("sda")), (4.0, labels("sdb"))],
        ],
    );
    write_status(&status, &report(true, 95, Vec::new()));
    let registry = registry(Some(&trace), &status);
    let output =
        run(&registry, "evidence.series", json!({ "series": "mem.used_percent" }), full_grant())
            .unwrap();
    assert_eq!(output.value["points"], 4);
    assert_eq!(output.value["label_sets"], 2);
    assert_eq!(output.value["mean"], 2.5);
}

#[test]
fn non_finite_values_are_left_out() {
    let (_directory, trace, status) = fixture(&[1.0, f64::NAN, 3.0]);
    let registry = registry(Some(&trace), &status);
    let output =
        run(&registry, "evidence.series", json!({ "series": "mem.used_percent" }), full_grant())
            .unwrap();
    assert_eq!(output.value["points"], 2);
    assert_eq!(output.value["mean"], 2.0);
}

#[test]
fn the_grant_scope_names_the_series_that_may_be_read() {
    let (_directory, trace, status) = fixture(&[1.0]);
    let registry = registry(Some(&trace), &status);
    let narrow = grant(vec![Capability::new("series.read", Scope::names(&["cpu.used_percent"]))]);
    let error = run(&registry, "evidence.series", json!({ "series": "mem.used_percent" }), narrow)
        .unwrap_err();
    assert!(matches!(error, ToolError::Denied(_)));
    let none = grant(Vec::new());
    let error = run(&registry, "evidence.series", json!({ "series": "mem.used_percent" }), none)
        .unwrap_err();
    assert!(matches!(error, ToolError::Denied(_)));
}

#[test]
fn a_last_points_value_above_the_bound_is_refused_by_the_schema() {
    let (_directory, trace, status) = fixture(&[1.0]);
    let registry = registry(Some(&trace), &status);
    let refused = refusal(
        &registry,
        "evidence.series",
        json!({ "series": "mem.used_percent", "last_points": 1001 }),
        full_grant(),
    );
    assert!(matches!(refused, Refusal::Schema(_)), "{refused:?}");
}

#[test]
fn a_series_name_with_path_characters_is_refused_by_the_schema() {
    let (_directory, trace, status) = fixture(&[1.0]);
    let registry = registry(Some(&trace), &status);
    for name in ["../etc/passwd", "mem used", "", "a\nb"] {
        let refused =
            refusal(&registry, "evidence.series", json!({ "series": name }), full_grant());
        assert!(matches!(refused, Refusal::Schema(_)), "{name:?}: {refused:?}");
    }
}

#[test]
fn a_torn_last_line_is_reported_and_the_rest_is_used() {
    let (_directory, trace, status) = fixture(&[1.0, 2.0, 3.0]);
    let mut bytes = std::fs::read(&trace).unwrap();
    bytes.extend_from_slice(b"{\"t\":5000000,\"s\":[[");
    std::fs::write(&trace, bytes).unwrap();
    let registry = registry(Some(&trace), &status);
    let output =
        run(&registry, "evidence.series", json!({ "series": "mem.used_percent" }), full_grant())
            .unwrap();
    assert_eq!(output.value["points"], 3);
    assert_eq!(output.value["trace_truncated"], true);
}

#[test]
fn a_missing_trace_is_a_failure() {
    let directory = tempfile::tempdir().unwrap();
    let status = directory.path().join("status.json");
    write_status(&status, &report(true, 95, Vec::new()));
    let registry = registry(Some(&directory.path().join("absent.jsonl")), &status);
    let error =
        run(&registry, "evidence.series", json!({ "series": "mem.used_percent" }), full_grant())
            .unwrap_err();
    assert!(matches!(error, ToolError::Failed(_)));
}

#[test]
fn without_a_trace_the_series_tool_is_not_registered() {
    let directory = tempfile::tempdir().unwrap();
    let registry = registry(None, &directory.path().join("status.json"));
    assert_eq!(registry.names(), ["incidents.list", "status.read"]);
    let with = common::registry(
        Some(&directory.path().join("trace.jsonl")),
        &directory.path().join("status.json"),
    );
    assert_eq!(with.names(), ["evidence.series", "incidents.list", "status.read"]);
}

#[test]
fn a_cancelled_call_does_not_read_the_trace() {
    let (_directory, trace, status) = fixture(&[1.0, 2.0]);
    let registry = registry(Some(&trace), &status);
    let cancel = CancelToken::new();
    cancel.cancel();
    let error = run_with(
        &registry,
        "evidence.series",
        json!({ "series": "mem.used_percent" }),
        full_grant(),
        &cancel,
    )
    .unwrap_err();
    assert!(matches!(error, ToolError::Cancelled));
}

#[test]
fn a_large_trace_is_summarised_within_the_requested_window() {
    let values: Vec<f64> = (0..3_000).map(f64::from).collect();
    let (_directory, trace, status) = fixture(&values);
    let registry = registry(Some(&trace), &status);
    let output = run(
        &registry,
        "evidence.series",
        json!({ "series": "mem.used_percent", "last_points": 1000 }),
        full_grant(),
    )
    .unwrap();
    assert_eq!(output.value["points"], 1000);
    assert_eq!(output.value["min"], 2000.0);
    assert_eq!(output.value["last"], 2999.0);
}

#[test]
fn a_scan_that_reaches_its_round_limit_says_so() {
    let (_directory, trace, _status) = fixture(&[1.0, 2.0, 3.0, 4.0, 5.0]);
    let registry = sysora_tool::Registry::new();
    registry
        .register(
            std::sync::Arc::new(sysora_evidence::SeriesSummary::new(trace).scanning_at_most(3)),
            sysora_tool::Admission::Builtin,
        )
        .unwrap();
    let output =
        run(&registry, "evidence.series", json!({ "series": "mem.used_percent" }), full_grant())
            .unwrap();
    assert_eq!(output.value["points"], 3);
    assert_eq!(output.value["scan_limited"], true);
    assert_eq!(output.value["last"], 3.0);
}
