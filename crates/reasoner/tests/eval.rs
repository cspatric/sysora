#![allow(clippy::unwrap_used)]

mod support;

use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;

use serde_json::json;
use support::{Scripted, finish, gateway, good_proposal, quick_limits, text, tools};
use sysora_provider::DataClass;
use sysora_reasoner::Role;
use sysora_reasoner::eval::{
    ARM_CHEAPEST, ARM_RAW, ARM_REASONER, AnswerKey, EVAL_SCHEMA, LabRun, ModelArm, Verdict,
    evaluate, runs_in,
};

const SERIES: [(&str, &str); 12] = [
    ("mem.total_bytes", "{}"),
    ("mem.available_bytes", "{}"),
    ("cpu.procs_running", "{}"),
    ("cpu.cores", "{}"),
    ("pressure.some_avg10", "{\"resource\":\"cpu\"}"),
    ("pressure.some_avg10", "{\"resource\":\"memory\"}"),
    ("pressure.some_avg10", "{\"resource\":\"io\"}"),
    ("cgroup.memory_current_bytes", "{\"cgroup\":\"app/svc\"}"),
    ("cgroup.memory_limit_bytes", "{\"cgroup\":\"app/svc\"}"),
    ("cgroup.memory_limit_hits_total", "{\"cgroup\":\"app/svc\"}"),
    ("cgroup.memory_oom_kills_total", "{\"cgroup\":\"app/svc\"}"),
    ("cgroup.pressure_some_avg10", "{\"cgroup\":\"app/svc\",\"resource\":\"memory\"}"),
];

const AT: i64 = 10_000;

fn trace(values: [f64; 12]) -> String {
    let mut out = String::from("{\"trace\":\"header\",\"schema\":1}\n");
    for (id, (metric, labels)) in SERIES.iter().enumerate() {
        let _ = writeln!(
            out,
            "{{\"trace\":\"series\",\"id\":{id},\"metric\":\"{metric}\",\"labels\":{labels}}}"
        );
    }
    let pairs: Vec<String> =
        values.iter().enumerate().map(|(id, value)| format!("[{id},{value}]")).collect();
    let _ = writeln!(out, "{{\"trace\":\"tick\",\"at\":{AT},\"values\":[{}]}}", pairs.join(","));
    out
}

fn at_the_limit() -> String {
    trace([
        8_589_934_592.0,
        6_442_450_944.0,
        1.0,
        4.0,
        0.0,
        0.5,
        0.0,
        990_000_000.0,
        1_000_000_000.0,
        12.0,
        1.0,
        40.0,
    ])
}

fn quiet() -> String {
    trace([
        8_589_934_592.0,
        7_516_192_768.0,
        1.0,
        4.0,
        0.0,
        0.0,
        0.0,
        100_000_000.0,
        1_000_000_000.0,
        0.0,
        0.0,
        0.0,
    ])
}

fn near_the_limit_without_events() -> String {
    trace([
        8_589_934_592.0,
        7_516_192_768.0,
        1.0,
        4.0,
        0.0,
        0.0,
        0.0,
        940_000_000.0,
        1_000_000_000.0,
        0.0,
        0.0,
        0.0,
    ])
}

fn timeline(mechanism: Option<&str>) -> String {
    let mut text =
        String::from("schema = 1\n[tolerance]\nbefore_seconds = 5\nafter_seconds = 60\n");
    if let Some(mechanism) = mechanism {
        let _ = write!(
            text,
            "[[fault]]\nid = \"f1\"\nmechanism = \"{mechanism}\"\nonset = 8000\nend = 20000\n"
        );
    }
    text
}

fn finding(at: i64, labels: &str) -> String {
    format!(
        "{{\"record\":\"finding\",\"at\":{at},\"rule\":\"r\",\"domain\":\"memory\",\"phase\":\"raised\",\"metric\":\"m\",\"labels\":{labels}}}\n"
    )
}

fn write_run(root: &Path, name: &str, trace: &str, timeline: &str, alerts: &str) {
    let directory = root.join(name);
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("trace.jsonl"), trace).unwrap();
    std::fs::write(directory.join("timeline.toml"), timeline).unwrap();
    std::fs::write(directory.join("alerts.jsonl"), alerts).unwrap();
}

fn lab() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let group = "{\"cgroup\":\"app/svc\"}";
    write_run(
        root.path(),
        "a-limit",
        &at_the_limit(),
        &timeline(Some("memory_pressure")),
        &finding(AT, group),
    );
    write_run(
        root.path(),
        "b-network",
        &quiet(),
        &timeline(Some("network_delay")),
        &finding(AT, "{}"),
    );
    write_run(root.path(), "c-control", &quiet(), &timeline(None), &finding(AT, "{}"));
    write_run(
        root.path(),
        "d-unkeyed",
        &quiet(),
        &timeline(Some("cosmic_rays")),
        &finding(AT, "{}"),
    );
    write_run(root.path(), "e-silent", &quiet(), &timeline(Some("memory_pressure")), "");
    root
}

fn arm<'a>(
    card: &'a sysora_reasoner::eval::Scorecard,
    name: &str,
) -> &'a sysora_reasoner::eval::ArmReport {
    card.arms.iter().find(|arm| arm.name == name).unwrap()
}

fn verdict(arm: &sysora_reasoner::eval::ArmReport, run: &str) -> Verdict {
    arm.results.iter().find(|result| result.run == run).unwrap().verdict
}

fn evaluate_lab(model: Option<&ModelArm>) -> sysora_reasoner::eval::Scorecard {
    let root = lab();
    let runs = runs_in(root.path()).unwrap();
    assert_eq!(runs.len(), 5);
    evaluate(&runs, &AnswerKey::builtin().unwrap(), model).unwrap()
}

#[test]
fn the_two_baselines_score_every_investigated_run_and_skip_the_rest_with_a_reason() {
    let card = evaluate_lab(None);
    assert_eq!(card.schema, EVAL_SCHEMA);
    assert_eq!(card.runs, 5);
    assert_eq!(card.cases, 3);
    let skipped: Vec<(&str, bool)> =
        card.skipped.iter().map(|item| (item.run.as_str(), !item.reason.is_empty())).collect();
    assert_eq!(skipped, [("d-unkeyed", true), ("e-silent", true)]);
    for name in [ARM_RAW, ARM_CHEAPEST] {
        let baseline = arm(&card, name);
        assert!(baseline.ran);
        assert_eq!(baseline.results.len(), 3);
        assert_eq!(verdict(baseline, "a-limit"), Verdict::Correct);
        assert_eq!(verdict(baseline, "b-network"), Verdict::Correct);
        assert_eq!(verdict(baseline, "c-control"), Verdict::Correct);
        assert_eq!(baseline.groups["all"].cases, 3);
        assert_eq!(baseline.groups["all"].correct, 3);
        assert_eq!(baseline.groups["observable_fault"].cases, 1);
        assert_eq!(baseline.groups["outside_vocabulary"].abstained, 1);
        assert_eq!(baseline.groups["control"].cases, 1);
    }
}

#[test]
fn a_baseline_does_not_get_credit_for_a_guess_on_a_run_where_the_right_answer_is_to_abstain() {
    let root = tempfile::tempdir().unwrap();
    write_run(
        root.path(),
        "limit-but-network",
        &at_the_limit(),
        &timeline(Some("network_delay")),
        &finding(AT, "{\"cgroup\":\"app/svc\"}"),
    );
    let runs = runs_in(root.path()).unwrap();
    let card = evaluate(&runs, &AnswerKey::builtin().unwrap(), None).unwrap();
    let raw = arm(&card, ARM_RAW);
    assert_eq!(verdict(raw, "limit-but-network"), Verdict::Wrong);
    assert_eq!(raw.groups["outside_vocabulary"].wrong, 1);
}

#[test]
fn a_baseline_that_is_not_sure_escalates_and_is_not_charged_with_a_claim() {
    let root = tempfile::tempdir().unwrap();
    write_run(
        root.path(),
        "near-limit",
        &near_the_limit_without_events(),
        &timeline(Some("memory_pressure")),
        &finding(AT, "{\"cgroup\":\"app/svc\"}"),
    );
    let runs = runs_in(root.path()).unwrap();
    let card = evaluate(&runs, &AnswerKey::builtin().unwrap(), None).unwrap();
    for name in [ARM_RAW, ARM_CHEAPEST] {
        let result = &arm(&card, name).results[0];
        assert!(result.escalated, "{name}");
        assert!(result.answer.mechanism.is_none(), "{name}");
        assert_eq!(result.verdict, Verdict::Missed, "{name}");
        assert_eq!(result.unsupported_claims, 0, "{name}");
        assert!(result.note.is_some(), "{name}");
        assert_eq!(arm(&card, name).groups["observable_fault"].missed, 1);
        assert_eq!(arm(&card, name).groups["observable_fault"].wrong, 0);
    }
}

#[test]
fn both_baselines_report_the_probes_they_ran_and_what_they_cost() {
    let card = evaluate_lab(None);
    for name in [ARM_RAW, ARM_CHEAPEST] {
        let baseline = arm(&card, name);
        let probes: usize = baseline.results.iter().map(|result| result.probes).sum();
        let cost: f64 = baseline.results.iter().map(|result| result.probe_cost).sum();
        assert_ne!(probes, 0);
        assert_eq!(baseline.groups["all"].probes, probes);
        assert!(cost > 0.0);
        assert!((baseline.groups["all"].probe_cost - cost).abs() < 1e-9);
        let escalated: Vec<&str> = baseline
            .results
            .iter()
            .filter(|result| result.escalated)
            .map(|result| result.run.as_str())
            .collect();
        assert_eq!(escalated, ["b-network", "c-control"]);
        assert_eq!(baseline.groups["all"].escalated, 2);
    }
}

#[test]
fn the_same_recordings_always_give_the_same_scores() {
    let first = evaluate_lab(None);
    let again = evaluate_lab(None);
    for name in [ARM_RAW, ARM_CHEAPEST] {
        assert_eq!(arm(&first, name).groups, arm(&again, name).groups);
        let verdicts =
            |card: &sysora_reasoner::eval::Scorecard| -> Vec<(String, Verdict, Option<String>)> {
                arm(card, name)
                    .results
                    .iter()
                    .map(|result| {
                        (result.run.clone(), result.verdict, result.answer.mechanism.clone())
                    })
                    .collect()
            };
        assert_eq!(verdicts(&first), verdicts(&again));
    }
}

#[test]
fn without_a_provider_the_model_arm_is_reported_as_not_run_and_scores_nothing() {
    let card = evaluate_lab(None);
    let model = arm(&card, ARM_REASONER);
    assert!(!model.ran);
    assert_eq!(model.results.len(), 0);
    assert!(model.note.as_deref().unwrap().contains("--provider"));
    let text = card.to_text();
    assert!(text.contains("not run"));
    let parsed: serde_json::Value = serde_json::from_str(&card.to_json()).unwrap();
    assert_eq!(parsed["arms"][2]["ran"], json!(false));
    assert_eq!(parsed["schema"], json!(EVAL_SCHEMA));
}

#[test]
fn the_report_carries_no_path_host_name_or_labels_of_the_recordings() {
    let card = evaluate_lab(None);
    let text = format!("{}{}", card.to_text(), card.to_json());
    for forbidden in ["app/svc", "/tmp", "trace.jsonl", "timeline.toml"] {
        assert!(!text.contains(forbidden), "{forbidden} leaked into the report");
    }
}

fn model_arm(provider: &Arc<Scripted>) -> ModelArm {
    ModelArm {
        gateway: gateway(provider, DataClass::Local, tools(), quick_limits(), None),
        role: Role::reasoner(),
    }
}

fn limit_proposal() -> serde_json::Value {
    let mut proposal = good_proposal();
    proposal["quotes"] = json!([]);
    proposal
}

#[test]
fn a_model_that_gives_a_checked_diagnosis_is_scored_and_one_the_checks_refuse_is_an_escalation() {
    let provider = Scripted::new(tools(), |_, index, _| Ok(finish(index, &limit_proposal())));
    let card = evaluate_lab(Some(&model_arm(&provider)));
    let model = arm(&card, ARM_REASONER);
    assert!(model.ran);
    assert!(model.note.is_none());
    assert_eq!(model.results.len(), 3);
    let limit = model.results.iter().find(|result| result.run == "a-limit").unwrap();
    assert_eq!(limit.verdict, Verdict::Correct);
    assert_eq!(limit.answer.mechanism.as_deref(), Some("memory_cgroup_limit"));
    assert!(!limit.escalated);
    for run in ["b-network", "c-control"] {
        let result = model.results.iter().find(|result| result.run == run).unwrap();
        assert!(result.escalated, "{run}: a claim with no evidence behind it must not be accepted");
        assert!(result.answer.mechanism.is_none());
        assert!(result.note.is_some());
    }
    assert_eq!(model.groups["all"].escalated, 2);
}

#[test]
fn a_model_that_gives_no_usable_answer_is_scored_as_an_abstention_with_the_reason_recorded() {
    let provider = Scripted::new(tools(), |_, _, _| Ok(text("I cannot say")));
    let card = evaluate_lab(Some(&model_arm(&provider)));
    let model = arm(&card, ARM_REASONER);
    assert!(model.ran);
    let limit = model.results.iter().find(|result| result.run == "a-limit").unwrap();
    assert_eq!(limit.verdict, Verdict::Missed);
    assert!(limit.answer.mechanism.is_none());
    assert!(limit.escalated);
    assert!(limit.note.is_some());
    assert_eq!(model.groups["all"].escalated, 3);
}

#[test]
fn a_provider_that_cannot_be_reached_escalates_every_case_and_says_why() {
    let provider = Scripted::new(tools(), |_, _, _| Err(support::unreachable()));
    let card = evaluate_lab(Some(&model_arm(&provider)));
    let model = arm(&card, ARM_REASONER);
    assert_eq!(model.results.len(), 3);
    assert!(model.results.iter().all(|result| result.escalated));
    assert!(model.results.iter().all(|result| result.note.as_deref() == Some("model_unreachable")));
}

fn finding_in(domain: &str, at: i64, labels: &str) -> String {
    finding(at, labels).replace("\"domain\":\"memory\"", &format!("\"domain\":\"{domain}\""))
}

#[test]
fn a_finding_of_a_known_condition_does_not_open_the_case_and_a_quiet_control_is_not_scored() {
    let root = tempfile::tempdir().unwrap();
    let condition = "[[condition]]\nid = \"full\"\ndomains = [\"storage\"]\n";
    write_run(
        root.path(),
        "a-known-first",
        &at_the_limit(),
        &format!("{}{condition}", timeline(Some("memory_pressure"))),
        &[finding_in("storage", AT - 1_000, "{}"), finding(AT, "{\"cgroup\":\"app/svc\"}")]
            .concat(),
    );
    write_run(
        root.path(),
        "b-quiet-control",
        &quiet(),
        &format!("{}{condition}", timeline(None)),
        &finding_in("storage", AT, "{}"),
    );
    let runs = runs_in(root.path()).unwrap();
    let card = evaluate(&runs, &AnswerKey::builtin().unwrap(), None).unwrap();
    assert_eq!(card.cases, 1);
    assert_eq!(card.skipped.len(), 1);
    assert_eq!(card.skipped[0].run, "b-quiet-control");
    assert!(card.skipped[0].reason.contains("known conditions"));
    for name in [ARM_RAW, ARM_CHEAPEST] {
        assert_eq!(verdict(arm(&card, name), "a-known-first"), Verdict::Correct);
        assert_eq!(arm(&card, name).groups["control"].cases, 0);
    }
}

#[test]
fn a_directory_that_is_one_run_loads_as_one_run() {
    let root = lab();
    let one = LabRun::load(&root.path().join("a-limit")).unwrap();
    assert_eq!(one.name, "a-limit");
    assert_eq!(one.faults.len(), 1);
    assert_eq!(runs_in(&root.path().join("a-limit")).unwrap().len(), 1);
}
