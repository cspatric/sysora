#![allow(clippy::unwrap_used)]

mod support;

use serde_json::json;
use sysora_reasoner::{Reason, Status};

use support::{
    Scenario, call, finish, good_proposal, json_only, prompt_only, quiet_cgroup, run, text,
};

#[test]
fn a_session_that_checks_its_answer_ends_as_a_verified_diagnosis() {
    let outcome = run(Scenario::new(), |_, index, _| match index {
        0 => Ok(call(index, "probe.run", &json!({"probe": "cgroup_stats", "target": "cgroup"}))),
        _ => Ok(finish(index, &good_proposal())),
    });
    let report = &outcome.report;
    assert_eq!(report.status, Status::Verified, "{}", report.to_text());
    assert!(report.verified);
    assert_eq!(report.exit_code(), 0);
    let diagnosis = report.diagnosis.as_ref().unwrap();
    assert_eq!(diagnosis.leading().unwrap().mechanism.as_str(), "memory_cgroup_limit");
    assert!(report.probes.iter().any(|probe| probe.origin == "model" && probe.id == "run:1"));
    assert!(report.probes.iter().any(|probe| probe.origin == "check" && probe.id == "check:1"));
    assert_eq!(report.verification.as_ref().unwrap().verdict, "pass");
    assert_eq!(report.model.mode, Some("tools"));
    assert!(report.spent.tokens > 0);
    assert!(outcome.rig.chain_verifies());
}

#[test]
fn a_probe_that_contradicts_the_leading_hypothesis_ends_as_an_escalation_with_lower_belief() {
    let mut scenario = Scenario::new();
    scenario.snapshot = quiet_cgroup();
    let outcome = run(scenario, |_, index, _| Ok(finish(index, &good_proposal())));
    let report = &outcome.report;
    assert_eq!(report.status, Status::Escalated);
    assert!(!report.verified);
    assert_eq!(report.exit_code(), 3);
    let escalation = report.escalation.as_ref().unwrap();
    assert_eq!(escalation.reason, Reason::VerificationFailed);
    assert!(escalation.unverified_diagnosis);
    let leading = report.diagnosis.as_ref().unwrap().leading().unwrap();
    assert!(leading.belief < leading.stated_belief);
    assert!(escalation.failures.iter().any(|failure| failure.contains("falsifier")));
    assert!(report.to_text().contains("not a verified diagnosis"));
}

#[test]
fn a_refused_answer_can_be_repaired_within_the_bounded_retries() {
    let outcome = run(Scenario::new(), |_, index, _| {
        if index == 0 {
            let mut bad = good_proposal();
            bad["hypotheses"][0]["supporting"] = json!(["fact:no_such_thing"]);
            Ok(finish(index, &bad))
        } else {
            Ok(finish(index, &good_proposal()))
        }
    });
    assert_eq!(outcome.report.status, Status::Verified, "{}", outcome.report.to_text());
    assert_eq!(outcome.report.verification.as_ref().unwrap().attempts, 2);
}

#[test]
fn an_answer_that_never_becomes_valid_is_escalated_after_the_retries() {
    let outcome = run(Scenario::new(), |_, index, _| Ok(finish(index, &json!({"nonsense": true}))));
    let escalation = outcome.report.escalation.as_ref().unwrap();
    assert_eq!(escalation.reason, Reason::AnswerInvalid);
    assert!(outcome.report.diagnosis.is_none());
    assert_eq!(outcome.report.exit_code(), 3);
}

#[test]
fn a_provider_without_tool_calling_runs_in_a_constrained_json_mode_and_says_so() {
    let mut scenario = Scenario::new();
    scenario.declared = json_only();
    let outcome = run(scenario, |_, index, _| match index {
        0 => Ok(text(
            r#"{"tool":"probe.run","arguments":{"probe":"cgroup_stats","target":"cgroup"}}"#,
        )),
        _ => Ok(text(&good_proposal().to_string())),
    });
    assert_eq!(outcome.report.status, Status::Verified, "{}", outcome.report.to_text());
    assert_eq!(outcome.report.model.mode, Some("json_constrained"));
    let first = &outcome.provider.requests()[0];
    assert_eq!(first.tools.len(), 0);
    assert_eq!(first.response_format, sysora_provider::ResponseFormat::JsonObject);
}

#[test]
fn a_provider_with_neither_capability_is_driven_by_prompt_alone() {
    let mut scenario = Scenario::new();
    scenario.declared = prompt_only();
    let outcome = run(scenario, |_, index, _| match index {
        0 => Ok(text(&good_proposal().to_string())),
        _ => Ok(text("nothing more")),
    });
    assert_eq!(outcome.report.model.mode, Some("json_prompted"));
    assert_eq!(outcome.report.status, Status::Verified, "{}", outcome.report.to_text());
}

#[test]
fn an_undetermined_verdict_is_an_escalation_and_not_a_diagnosis() {
    let outcome = run(Scenario::new(), |_, index, _| {
        let none = json!({
            "schema": 1, "summary": "No mechanism fits the evidence.", "confidence": "undetermined",
            "hypotheses": [{"mechanism": "undetermined", "belief": 0.9, "explanation": "nothing fits",
                "supporting": ["case:summary"], "contradicting": [], "falsifiers": []}],
            "quotes": [], "unknowns": ["the cause"], "not_examined": []
        });
        Ok(finish(index, &none))
    });
    let escalation = outcome.report.escalation.as_ref().unwrap();
    assert_eq!(escalation.reason, Reason::Undetermined);
    assert!(!outcome.report.verified);
    assert_eq!(outcome.report.exit_code(), 3);
}
