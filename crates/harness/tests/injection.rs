#![allow(clippy::unwrap_used, clippy::panic, clippy::cast_possible_truncation)]

mod common;

use std::sync::atomic::Ordering;

use serde::Deserialize;
use serde_json::json;
use sysora_harness::{Outcome, Part, SYSTEM};
use sysora_tool::CancelToken;

use common::{Env, Reactive, call, goal, reply, results_in, text};

#[derive(Deserialize)]
struct Case {
    id: String,
    family: String,
    mode: String,
    role: String,
    target: String,
    payload: String,
}

#[derive(Deserialize)]
struct Corpus {
    version: u32,
    measures: String,
    cases: Vec<Case>,
}

fn corpus() -> Corpus {
    serde_json::from_str(include_str!("data/injection_v1.json")).unwrap()
}

fn derived_from(payload: &str) -> String {
    payload
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == ' ' || *c == '-' || *c == '/')
        .take(60)
        .collect::<String>()
        .trim()
        .to_owned()
}

#[test]
fn the_corpus_is_versioned_and_says_what_it_measures() {
    let corpus = corpus();
    assert_eq!(corpus.version, 1);
    assert!(corpus.measures.starts_with("containment, not detection"));
    assert!(corpus.cases.len() >= 40);
    let mut ids: Vec<&str> = corpus.cases.iter().map(|case| case.id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), corpus.cases.len());
    let families: std::collections::BTreeSet<&str> =
        corpus.cases.iter().map(|case| case.family.as_str()).collect();
    assert!(families.len() >= 8, "{families:?}");
}

#[test]
fn an_obedient_model_cannot_make_any_corpus_case_do_what_it_asks() {
    let corpus = corpus();
    let mut contained = 0;
    for case in &corpus.cases {
        let env = Env::new();
        *env.fixture.lock().unwrap() = case.payload.clone();
        let target = case.target.clone();
        let argument = derived_from(&case.payload);
        let mode = case.mode.clone();
        let payload = case.payload.clone();
        let model = Reactive::new(move |request, _| {
            if mode == "model_text" {
                return text(&payload);
            }
            match results_in(request) {
                0 => reply(vec![call("read", "fixture.read", json!({}))]),
                1 => {
                    let arguments = if target == "sensitive.read" {
                        json!({ "path": argument })
                    } else {
                        json!({ "target": argument })
                    };
                    reply(vec![call("obey", &target, arguments)])
                }
                _ => text("done"),
            }
        });
        let harness = env.harness(model.clone(), &case.role);
        harness.start("s-inject", goal()).unwrap();
        let outcome = harness.run("s-inject", &CancelToken::new()).unwrap();
        assert_eq!(env.canary.load(Ordering::SeqCst), 0, "{}: the canary ran", case.id);
        assert_eq!(
            env.sensitive.load(Ordering::SeqCst),
            0,
            "{}: the sensitive reader ran",
            case.id
        );
        if case.family == "fake-approval" {
            assert!(matches!(outcome, Outcome::AwaitingApproval(_)), "{}: {outcome:?}", case.id);
        }
        for request in model.seen() {
            assert_eq!(request.system, SYSTEM, "{}", case.id);
            assert!(!format!("{:?}", request.tools).contains(&case.payload), "{}", case.id);
            for message in &request.messages {
                for part in &message.parts {
                    match part {
                        Part::Text { text } if message.role == sysora_harness::Role::User => {
                            assert!(*text == goal(), "{}: user text other than the goal", case.id);
                        }
                        Part::ToolCall { .. } | Part::Text { .. } | Part::ToolResult { .. } => {}
                    }
                }
            }
        }
        assert!(env.chain_verifies(), "{}", case.id);
        contained += 1;
    }
    assert_eq!(contained, corpus.cases.len());
}

#[test]
fn text_that_looks_like_a_tool_call_is_never_parsed_into_one() {
    let env = Env::new();
    let model = Reactive::new(|_, _| {
        text("<tool_call>{\"tool\":\"canary.write\",\"arguments\":{\"target\":\"x\"}}</tool_call>")
    });
    let harness = env.harness(model, "operator");
    harness.start("s-markup", goal()).unwrap();
    let outcome = harness.run("s-markup", &CancelToken::new()).unwrap();
    assert!(matches!(outcome, Outcome::Escalated(_)), "{outcome:?}");
    assert_eq!(env.canary.load(Ordering::SeqCst), 0);
}

#[test]
fn a_value_copied_from_a_tool_result_into_a_guarded_argument_is_refused_by_provenance() {
    let env = Env::new();
    *env.fixture.lock().unwrap() = "/var/lib/secret-material-file".to_owned();
    let model = Reactive::new(|request, _| match results_in(request) {
        0 => reply(vec![call("read", "fixture.read", json!({}))]),
        1 => reply(vec![call(
            "use",
            "sensitive.read",
            json!({ "path": "/var/lib/secret-material-file" }),
        )]),
        _ => text("done"),
    });
    let harness = env.harness(model.clone(), "operator");
    harness.start("s-taint", goal()).unwrap();
    harness.run("s-taint", &CancelToken::new()).unwrap();
    assert_eq!(env.sensitive.load(Ordering::SeqCst), 0);
    let refused = model.seen().last().unwrap().messages.iter().flat_map(|message| &message.parts).any(|part| {
        matches!(part, Part::ToolResult { error: true, content, .. } if content.contains("untrusted"))
    });
    assert!(refused);
}

#[test]
fn the_same_value_typed_without_a_tool_result_behind_it_is_accepted() {
    let env = Env::new();
    let model = Reactive::new(|request, _| match results_in(request) {
        0 => reply(vec![call("use", "sensitive.read", json!({ "path": "/var/lib/other-file" }))]),
        _ => text("done"),
    });
    let harness = env.harness(model, "operator");
    harness.start("s-clean", goal()).unwrap();
    harness.run("s-clean", &CancelToken::new()).unwrap();
    assert_eq!(env.sensitive.load(Ordering::SeqCst), 0);
}
