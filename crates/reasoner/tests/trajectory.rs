#![allow(clippy::unwrap_used)]

mod support;

use std::path::PathBuf;

use serde_json::{Value, json};
use sysora_harness::SessionStore;
use sysora_provider::{FinishReason, Message, Part, Response, Sensitivity, ToolCall, Usage};
use sysora_reasoner::{Export, Role, Source, Terms, redactor, trajectory_line};
use sysora_redact::PrivacySettings;
use sysora_telemetry::Timestamp;

use support::{Outcome, Scenario, finish, good_proposal, run, unreachable};

const KEY: &str = "AKIAIOSFODNN7EXAMPLE";
const MAIL: &str = "ops@example.com";
const ADDRESS: &str = "192.0.2.44";
const UPDATE_VARIABLE: &str = "SYSORA_UPDATE_GOLDEN";

fn golden() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/trajectory-v1.jsonl")
}

fn reading_then_answering(index: usize) -> Response {
    if index == 0 {
        return Response {
            message: Message::new(
                sysora_provider::Role::Assistant,
                vec![
                    Part::Text {
                        text: format!("Reading the limits of {ADDRESS} first, contact {MAIL}."),
                        label: Sensitivity::Identifying,
                    },
                    Part::ToolCall(ToolCall {
                        id: "read 1".to_owned(),
                        name: "case.read".to_owned(),
                        arguments: json!({"section": "limitations"}),
                        label: Sensitivity::Identifying,
                    }),
                ],
            ),
            finish: FinishReason::ToolCalls,
            usage: Usage { input_tokens: Some(400), output_tokens: Some(60) },
            model: Some("script-1".to_owned()),
        };
    }
    let mut proposal = good_proposal();
    proposal["summary"] = json!(format!("The group is at its limit; the key {KEY} was seen."));
    finish(index, &proposal)
}

fn export(outcome: &Outcome, terms: Terms) -> Value {
    let store = SessionStore::new(outcome.rig.sessions_dir()).without_sync();
    let opened = store.open(&outcome.report.session).unwrap();
    let mut report = outcome.report.clone();
    report.spent.wall_ms = 1_500;
    let role = Role::reasoner();
    let export = Export {
        report: &report,
        state: &opened.state,
        role: &role,
        source: Source::Synthetic,
        terms,
        created_at: Timestamp::from_unix_millis(1_800_000_000_000),
    };
    let line = trajectory_line(&export, &redactor(&PrivacySettings::default()).unwrap()).unwrap();
    assert!(!line.contains('\n'));
    serde_json::from_str(&line).unwrap()
}

fn verified() -> Outcome {
    run(Scenario::new(), |_, index, _| Ok(reading_then_answering(index)))
}

#[test]
fn a_verified_session_exports_as_one_redacted_line_that_matches_the_golden_file() {
    let outcome = verified();
    assert!(outcome.report.verified, "{}", outcome.report.to_text());
    let record = export(&outcome, Terms::Unknown);
    let text = record.to_string();
    for secret in [KEY, MAIL, ADDRESS] {
        assert!(!text.contains(secret), "{secret} reached the trajectory");
    }
    assert_eq!(record["identity"]["role"], "reasoner");
    assert_eq!(record["outcomes"]["verifier_verdict"], "accept");
    assert_eq!(record["outcomes"]["verified"], true);
    assert_eq!(record["redaction"]["applied"], true);
    let kinds: Vec<&str> =
        record["events"].as_array().unwrap().iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert_eq!(kinds[..2], ["message", "message"]);
    assert!(kinds.contains(&"tool_call") && kinds.contains(&"observation"));
    let line = format!("{}\n", text.replace(env!("CARGO_PKG_VERSION"), "0.0.0"));
    let path = golden();
    if std::env::var_os(UPDATE_VARIABLE).is_some() {
        std::fs::write(&path, &line).unwrap();
    }
    let stored = std::fs::read_to_string(&path).unwrap();
    assert_eq!(line, stored, "run with {UPDATE_VARIABLE}=1 to rewrite {}", path.display());
}

#[test]
fn an_escalated_session_exports_its_escalation_and_claims_no_verification() {
    let outcome = run(Scenario::new(), |_, _, _| Err(unreachable()));
    assert!(!outcome.report.verified);
    let record = export(&outcome, Terms::OperatorOwn);
    assert_eq!(record["outputs"]["final_answer"], Value::Null);
    assert_eq!(record["outcomes"]["verifier_verdict"], "none");
    assert_eq!(record["outcomes"]["verified"], false);
    assert_eq!(record["provenance"]["producer"]["terms"], "operator-own");
    let reports = record["outputs"]["reports"].as_array().unwrap();
    assert!(reports.iter().any(|report| report["kind"] == "escalation"));
    assert!(reports.iter().all(|report| report["kind"] != "diagnosis"));
}

#[test]
fn the_same_session_exports_to_the_same_line_every_time() {
    let first = export(&verified(), Terms::Unknown);
    let again = export(&verified(), Terms::Unknown);
    assert_eq!(first, again);
}
