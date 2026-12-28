#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::json;
use sysora_policy::{
    ApprovalReason, Decision, DenyReason, MAX_CALLS, Policy, SimulationError, Verdict, describe,
    format_utc, parse_calls, simulate,
};
use sysora_tool::{
    Admission, Cost, Descriptor, Execution, ObjectSchema, Origin, Registry, RiskClass, Schema,
    Sensitivity, Tool, ToolError, ToolFacts, ToolOutput,
};

use common::{NOW, SATURDAY_NIGHT, now, resolver, sample};

fn facts() -> BTreeMap<String, ToolFacts> {
    let mut known = BTreeMap::new();
    known.insert(
        "evidence.series".to_owned(),
        ToolFacts { risk: RiskClass::Read, sensitivity: Sensitivity::Aggregate, reversible: false },
    );
    known.insert(
        "action.memory_high".to_owned(),
        ToolFacts {
            risk: RiskClass::WriteHost,
            sensitivity: Sensitivity::Aggregate,
            reversible: true,
        },
    );
    known
}

fn run(policy: &Policy, text: &str) -> Result<Vec<sysora_policy::Simulated>, SimulationError> {
    simulate(policy, &parse_calls(text).unwrap(), &facts(), &resolver(), now())
}

#[test]
fn a_file_may_hold_one_call_a_list_or_an_object_with_calls() {
    let one = r#"{ "role": "diagnoser", "tool": "evidence.series" }"#;
    assert_eq!(parse_calls(one).unwrap().len(), 1);
    let list = r#"[{ "role": "a", "tool": "x.y" }, { "role": "b", "tool": "x.z" }]"#;
    assert_eq!(parse_calls(list).unwrap().len(), 2);
    let wrapped = r#"{ "calls": [{ "role": "a", "tool": "x.y" }] }"#;
    assert_eq!(parse_calls(wrapped).unwrap().len(), 1);
    assert_eq!(parse_calls("[]").unwrap().len(), 0);
}

#[test]
fn unknown_fields_and_bad_values_are_refused() {
    for text in [
        "",
        "null",
        "42",
        r#"{ "role": "a" }"#,
        r#"{ "role": "a", "tool": "x.y", "sudo": true }"#,
        r#"{ "role": "a", "tool": "x.y", "risk": "root" }"#,
        r#"{ "calls": [{ "role": "a" }] }"#,
        r#"{ "calls": [], "extra": 1 }"#,
        r"[1, 2]",
    ] {
        assert!(matches!(parse_calls(text), Err(SimulationError::Parse(_))), "{text:?}");
    }
}

#[test]
fn the_size_and_the_count_of_calls_are_bounded() {
    let call = r#"{ "role": "a", "tool": "x.y" }"#;
    let many = format!("[{}]", vec![call; MAX_CALLS + 1].join(","));
    assert!(matches!(parse_calls(&many), Err(SimulationError::TooMany)));
    let exactly = format!("[{}]", vec![call; MAX_CALLS].join(","));
    assert_eq!(parse_calls(&exactly).unwrap().len(), MAX_CALLS);
    let big = format!(
        "[{}]",
        vec![
            format!(
                r#"{{ "role": "a", "tool": "x.y", "arguments": {{ "n": "{}" }} }}"#,
                "z".repeat(4_000)
            );
            300
        ]
        .join(",")
    );
    assert!(matches!(parse_calls(&big), Err(SimulationError::TooLarge)));
}

#[test]
fn a_simulated_call_gets_the_decision_the_policy_would_give() {
    let policy = sample();
    let text = r#"[
        { "role": "diagnoser", "tool": "evidence.series",
          "arguments": { "series": "mem.used_percent", "seconds": 60 } },
        { "role": "diagnoser", "tool": "evidence.series",
          "arguments": { "series": "disk.used_percent", "seconds": 60 } },
        { "role": "operator", "tool": "action.memory_high",
          "arguments": { "bytes": 1073741824, "cgroup": "/sys/fs/cgroup/system.slice" } },
        { "role": "steward", "tool": "action.memory_high", "at": "2026-12-19T03:00:00Z",
          "arguments": { "bytes": 1073741824, "cgroup": "/sys/fs/cgroup/system.slice" } }
    ]"#;
    let results = run(&policy, text).unwrap();
    let verdicts: Vec<Verdict> =
        results.iter().map(|result| result.evaluation.decision.verdict()).collect();
    assert_eq!(verdicts, [Verdict::Allow, Verdict::Deny, Verdict::NeedsApproval, Verdict::Allow]);
    assert_eq!(results[0].id, "call-1");
    assert_eq!(results[3].index, 4);
    assert_eq!(results[3].at, common::at(SATURDAY_NIGHT));
    assert_eq!(results[0].at, common::at(NOW));
    assert!(results.iter().all(|result| !result.notes.is_empty()));
    assert!(matches!(
        &results[1].evaluation.decision,
        Decision::Deny { reason: DenyReason::ArgumentNotAllowed(name), .. } if name == "series"
    ));
    assert!(matches!(
        &results[2].evaluation.decision,
        Decision::NeedsApproval { why: ApprovalReason::WritesNeedApproval, .. }
    ));
}

#[test]
fn calls_in_one_file_share_the_rate_limit() {
    let policy = sample();
    let call = r#"{ "role": "diagnoser", "tool": "evidence.series", "arguments": { "series": "mem.used_percent", "seconds": 60 } }"#;
    let text = format!("[{}]", [call; 7].join(","));
    let results = run(&policy, &text).unwrap();
    let verdicts: Vec<Verdict> =
        results.iter().map(|result| result.evaluation.decision.verdict()).collect();
    assert_eq!(&verdicts[..5], [Verdict::Allow; 5]);
    assert_eq!(&verdicts[5..], [Verdict::Deny; 2]);
    assert!(matches!(
        &results[6].evaluation.decision,
        Decision::Deny { reason: DenyReason::RateLimited, .. }
    ));
}

#[test]
fn a_call_that_says_it_is_approved_is_simulated_as_approved() {
    let policy = sample();
    let text = r#"{ "role": "operator", "tool": "action.memory_high", "approved": true,
        "arguments": { "bytes": 1073741824, "cgroup": "/sys/fs/cgroup/system.slice" } }"#;
    let results = run(&policy, text).unwrap();
    assert!(matches!(results[0].evaluation.decision, Decision::Allow { approved: true, .. }));
    assert!(results[0].notes.iter().any(|note| note.contains("approved")));
}

#[test]
fn a_tool_the_facts_do_not_know_needs_its_risk_and_data_class_in_the_call() {
    let policy = sample();
    let unknown =
        r#"{ "role": "diagnoser", "tool": "files.read", "arguments": { "path": "/var/log" } }"#;
    assert!(matches!(run(&policy, unknown), Err(SimulationError::UnknownTool { index: 1, .. })));
    let only_risk = r#"{ "role": "diagnoser", "tool": "files.read", "risk": "read" }"#;
    assert!(matches!(run(&policy, only_risk), Err(SimulationError::UnknownTool { .. })));
    let described = r#"{ "role": "diagnoser", "tool": "files.read", "risk": "read", "sensitivity": "aggregate",
        "arguments": { "path": "/var/log" } }"#;
    assert_eq!(run(&policy, described).unwrap().len(), 1);
}

#[test]
fn a_call_cannot_contradict_what_is_known_about_the_tool() {
    let policy = sample();
    let wrong_risk = r#"{ "role": "diagnoser", "tool": "evidence.series", "risk": "read-only" }"#;
    assert!(parse_calls(wrong_risk).is_err());
    let cases = [
        r#"{ "role": "diagnoser", "tool": "evidence.series", "risk": "simulate" }"#,
        r#"{ "role": "diagnoser", "tool": "evidence.series", "sensitivity": "secret" }"#,
        r#"{ "role": "diagnoser", "tool": "evidence.series", "reversible": true }"#,
    ];
    for text in cases {
        assert!(
            matches!(run(&policy, text), Err(SimulationError::Contradicts { index: 1, .. })),
            "{text}"
        );
    }
    let agreeing = r#"{ "role": "diagnoser", "tool": "evidence.series", "risk": "read", "sensitivity": "aggregate", "reversible": false }"#;
    assert!(run(&policy, agreeing).is_ok());
}

#[test]
fn bad_times_and_bad_ids_name_the_call() {
    let policy = sample();
    let bad_time = r#"[{ "role": "a", "tool": "evidence.series" }, { "role": "a", "tool": "evidence.series", "at": "yesterday" }]"#;
    assert!(matches!(run(&policy, bad_time), Err(SimulationError::At { index: 2, .. })));
    let bad_id = r#"{ "role": "a", "tool": "evidence.series", "id": "has space" }"#;
    assert!(matches!(run(&policy, bad_id), Err(SimulationError::Invalid { index: 1, .. })));
    let bad_capability = r#"{ "role": "a", "tool": "evidence.series", "capabilities": [{ "kind": "Bad Kind", "scope": { "type": "any" } }] }"#;
    assert!(matches!(run(&policy, bad_capability), Err(SimulationError::Invalid { index: 1, .. })));
}

#[test]
fn a_registry_supplies_the_facts_of_its_tools() {
    struct Reader(Descriptor);
    impl Tool for Reader {
        fn descriptor(&self) -> &Descriptor {
            &self.0
        }
        fn requirements(
            &self,
            _: &serde_json::Value,
        ) -> Result<Vec<sysora_tool::Capability>, ToolError> {
            Ok(Vec::new())
        }
        fn execute(&self, _: &Execution<'_>) -> Result<ToolOutput, ToolError> {
            Ok(ToolOutput { value: json!({}), evidence: Vec::new() })
        }
    }
    let descriptor = Descriptor {
        name: "evidence.series".to_owned(),
        description: "Reads a series.".to_owned(),
        risk: RiskClass::Read,
        cost: Cost::new(1),
        input: Schema::object(ObjectSchema::new()),
        output: Schema::object(ObjectSchema::new()),
        output_sensitivity: Sensitivity::Restricted,
        idempotent: true,
        reversible: false,
        capability_kinds: Vec::new(),
        max_output_bytes: 256,
        timeout: std::time::Duration::from_secs(1),
        origin: Origin::Builtin,
    };
    let registry = Registry::new();
    registry.register(Arc::new(Reader(descriptor)), Admission::Builtin).unwrap();
    let policy = sample();
    let calls = parse_calls(r#"{ "role": "diagnoser", "tool": "evidence.series", "arguments": { "series": "mem.used_percent", "seconds": 60 } }"#).unwrap();
    let results = simulate(&policy, &calls, &registry, &resolver(), now()).unwrap();
    assert!(matches!(
        results[0].evaluation.decision,
        Decision::Deny {
            reason: DenyReason::SensitivityAboveRole { output: Sensitivity::Restricted, .. },
            ..
        }
    ));
}

#[test]
fn the_description_lists_roles_rules_and_the_default() {
    let lines = describe(&sample(), now());
    let text = lines.join("\n");
    assert!(lines[0].starts_with("policy "));
    assert!(text.contains("roles: 5"));
    assert!(text.contains(
        "operator: tools up to write-host, autonomy approve (L3), data up to restricted"
    ));
    assert!(text.contains("dormant: tools up to read, autonomy off (none), data up to aggregate"));
    assert!(text.contains("deny rules: 2"));
    assert!(text.contains("allow rules: 7"));
    assert!(text.contains("argument series: one of cpu.usage_percent, mem.used_percent"));
    assert!(text.contains("argument seconds: from 1 to 3600"));
    assert!(text.contains("rate: 5 per 1m"));
    assert!(text.contains("windows: sat,sun 02:00-05:00 UTC"));
    assert!(text.contains("expires: 2027-06-30T00:00:00Z"));
    assert!(text.contains("approval: never"));
    assert!(text.contains("tool: incidents.*"));
    assert!(text.contains("note: a person approves every termination"));
    assert!(text.ends_with("anything that no allow rule covers is denied"));
}

#[test]
fn the_description_marks_expired_rules() {
    let before = describe(&sample(), now());
    assert!(!before.iter().any(|line| line.contains("(expired)")));
    let late = common::at("2027-07-01T00:00:00Z");
    let after = describe(&sample(), late);
    assert!(after.iter().any(|line| line.contains("expires: 2027-06-30T00:00:00Z (expired)")));
    assert_eq!(format_utc(late), "2027-07-01T00:00:00Z");
}

#[test]
fn with_no_valid_policy_the_description_says_everything_is_denied() {
    let lines = describe(&Policy::deny_all(), now());
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("every request is denied"));
}
