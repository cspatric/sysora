#![allow(clippy::unwrap_used, clippy::panic, clippy::cast_possible_truncation)]

mod common;

use std::sync::atomic::Ordering;

use serde_json::json;
use sysora_harness::{Decided, Outcome, Part, Resolution};
use sysora_tool::CancelToken;

use common::{Env, Reactive, approval, call, finish, goal, reply, results_in};

fn write_then_finish(
    request: &sysora_harness::ModelRequest,
    _: usize,
) -> Result<sysora_harness::ModelResponse, sysora_harness::ModelError> {
    if results_in(request) == 0 {
        reply(vec![call("w1", "canary.write", json!({ "target": "volume-a" }))])
    } else {
        finish("f1", "the write was done", &["canary:done"])
    }
}

fn pending_of(outcome: &Outcome) -> sysora_harness::PendingApproval {
    match outcome {
        Outcome::AwaitingApproval(list) => list[0].clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_write_waits_for_approval_and_the_wait_survives_a_restart() {
    let env = Env::new();
    {
        let harness = env.harness(Reactive::new(write_then_finish), "operator");
        harness.start("s-approve", goal()).unwrap();
        let outcome = harness.run("s-approve", &CancelToken::new()).unwrap();
        let pending = pending_of(&outcome);
        assert_eq!(pending.tool, "canary.write");
        assert_eq!(env.canary.load(Ordering::SeqCst), 0);
        let again = harness.run("s-approve", &CancelToken::new()).unwrap();
        assert_eq!(pending_of(&again), pending);
    }
    let harness = env.harness(Reactive::new(write_then_finish), "operator");
    let state = harness.state("s-approve").unwrap();
    assert_eq!(state.status(), "awaiting_approval");
    let pending = harness.pending_list(&state).pop().unwrap();
    let notes = harness
        .resolve(
            "s-approve",
            &[Resolution {
                call: pending.call.clone(),
                decision: Decided::Grant(Box::new(approval(&pending.action, "restartnonce123456"))),
            }],
        )
        .unwrap();
    assert!(notes.is_empty(), "{notes:?}");
    let outcome = harness.run("s-approve", &CancelToken::new()).unwrap();
    assert!(matches!(outcome, Outcome::Finished { .. }), "{outcome:?}");
    assert_eq!(env.canary.load(Ordering::SeqCst), 1);
    let kinds = env.audit_kinds();
    for expected in ["approval_requested", "approval_resolved", "tool_executed"] {
        assert!(kinds.iter().any(|kind| kind == expected), "{expected} missing");
    }
    assert!(env.chain_verifies());
}

#[test]
fn resuming_without_a_model_executes_the_approved_call_and_reports_no_provider() {
    let env = Env::new();
    let harness = env.harness(Reactive::new(write_then_finish), "operator");
    harness.start("s-nomodel", goal()).unwrap();
    harness.run("s-nomodel", &CancelToken::new()).unwrap();
    let pending = harness.pending_list(&harness.state("s-nomodel").unwrap()).pop().unwrap();
    harness
        .resolve(
            "s-nomodel",
            &[Resolution {
                call: pending.call,
                decision: Decided::Grant(Box::new(approval(
                    &pending.action,
                    "nomodelnonce1234567",
                ))),
            }],
        )
        .unwrap();
    let outcome = harness.resume_without_model("s-nomodel", &CancelToken::new()).unwrap();
    let Outcome::Failed(message) = outcome else { panic!("{outcome:?}") };
    assert!(message.contains("no language model"));
    assert_eq!(env.canary.load(Ordering::SeqCst), 1);
}

#[test]
fn a_denied_approval_becomes_a_tool_error_and_the_session_goes_on() {
    let env = Env::new();
    let model = Reactive::new(|request, _| {
        if results_in(request) == 0 {
            reply(vec![call("w1", "canary.write", json!({ "target": "volume-a" }))])
        } else {
            finish("f1", "no write", &[])
        }
    });
    let harness = env.harness_with(model.clone(), "operator", env.store(), |_| {});
    harness.start("s-deny", goal()).unwrap();
    harness.run("s-deny", &CancelToken::new()).unwrap();
    harness
        .resolve(
            "s-deny",
            &[Resolution {
                call: "w1".to_owned(),
                decision: Decided::Deny { approver: "operator-1".to_owned() },
            }],
        )
        .unwrap();
    let outcome = harness.run("s-deny", &CancelToken::new()).unwrap();
    assert!(
        matches!(outcome, Outcome::Escalated(_)) || matches!(outcome, Outcome::Finished { .. }),
        "{outcome:?}"
    );
    assert_eq!(env.canary.load(Ordering::SeqCst), 0);
    let last = model.seen().pop().unwrap();
    let refused = last.messages.iter().flat_map(|message| &message.parts).any(|part| {
        matches!(part, Part::ToolResult { error: true, content, .. } if content.contains("denied"))
    });
    assert!(refused);
}

#[test]
fn an_approval_for_another_action_or_a_replayed_one_does_not_approve() {
    let env = Env::new();
    let harness = env.harness(Reactive::new(write_then_finish), "operator");
    harness.start("s-bad", goal()).unwrap();
    harness.run("s-bad", &CancelToken::new()).unwrap();
    let pending = harness.pending_list(&harness.state("s-bad").unwrap()).pop().unwrap();
    let other = sysora_audit::Digest::of(b"another action");
    let notes = harness
        .resolve(
            "s-bad",
            &[Resolution {
                call: pending.call.clone(),
                decision: Decided::Grant(Box::new(approval(&other, "wrongactionnonce123"))),
            }],
        )
        .unwrap();
    assert_eq!(notes.len(), 1);
    let outcome = harness.run("s-bad", &CancelToken::new()).unwrap();
    assert!(!matches!(outcome, Outcome::AwaitingApproval(_)));
    assert_eq!(env.canary.load(Ordering::SeqCst), 0);
    drop(harness);

    let second = env.harness(Reactive::new(write_then_finish), "operator");
    second.start("s-replay", goal()).unwrap();
    second.run("s-replay", &CancelToken::new()).unwrap();
    let pending = second.pending_list(&second.state("s-replay").unwrap()).pop().unwrap();
    let grant = approval(&pending.action, "replaynoncevalue1234");
    second
        .resolve(
            "s-replay",
            &[Resolution {
                call: pending.call.clone(),
                decision: Decided::Grant(Box::new(grant.clone())),
            }],
        )
        .unwrap();
    second.run("s-replay", &CancelToken::new()).unwrap();
    assert_eq!(env.canary.load(Ordering::SeqCst), 1);
    drop(second);

    let third = env.harness(Reactive::new(write_then_finish), "operator");
    third.start("s-replay-two", goal()).unwrap();
    third.run("s-replay-two", &CancelToken::new()).unwrap();
    let notes = third
        .resolve(
            "s-replay-two",
            &[Resolution { call: "w1".to_owned(), decision: Decided::Grant(Box::new(grant)) }],
        )
        .unwrap();
    assert_eq!(notes.len(), 1, "the nonce was already spent, even after a restart");
    third.run("s-replay-two", &CancelToken::new()).unwrap();
    assert_eq!(env.canary.load(Ordering::SeqCst), 1);
}

#[test]
fn resolving_a_call_that_is_not_pending_is_an_error() {
    let env = Env::new();
    let harness = env.harness(Reactive::new(write_then_finish), "operator");
    harness.start("s-none", goal()).unwrap();
    let error = harness
        .resolve(
            "s-none",
            &[Resolution {
                call: "ghost".to_owned(),
                decision: Decided::Deny { approver: "o".to_owned() },
            }],
        )
        .unwrap_err();
    assert!(matches!(error, sysora_harness::HarnessError::NoPending(_)));
}
