#![allow(clippy::unwrap_used, clippy::panic, clippy::cast_possible_truncation)]

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use serde_json::json;
use sysora_harness::{Decided, Entry, Fault, HarnessError, Outcome, Resolution, SessionError};
use sysora_tool::CancelToken;

use common::{Env, FailAt, Reactive, approval, call, finish, goal, reply, results_in};

fn series_flow(
    request: &sysora_harness::ModelRequest,
    _: usize,
) -> Result<sysora_harness::ModelResponse, sysora_harness::ModelError> {
    match results_in(request) {
        0 => reply(vec![call("c1", "echo.series", json!({ "name": "mem_used" }))]),
        1 => reply(vec![
            call("c2", "echo.series", json!({ "name": "cpu_used" })),
            call("c3", "plan", json!({ "steps": "then answer" })),
        ]),
        _ => finish("f1", "done", &["series:mem_used", "series:cpu_used"]),
    }
}

fn baseline() -> (Outcome, u64) {
    let env = Env::new();
    let harness = env.harness(Reactive::new(series_flow), "diagnoser");
    harness.start("s-base", goal()).unwrap();
    let outcome = harness.run("s-base", &CancelToken::new()).unwrap();
    let written = env.store().open("s-base").unwrap().log.entries_written();
    (outcome, written)
}

#[test]
fn a_crash_at_every_entry_boundary_leaves_a_session_that_resumes_to_the_same_result() {
    let (expected, written) = baseline();
    assert!(matches!(expected, Outcome::Finished { .. }));
    assert!(written >= 8);
    for fault in [Fault::Fail, Fault::Tear] {
        for at in 0..written {
            let env = Env::new();
            let store = env.store().with_failpoint(Arc::new(FailAt { at, fault }));
            let crashing = env.harness_with(Reactive::new(series_flow), "diagnoser", store, |_| {});
            let started = crashing.start("s-crash", goal());
            if at == 0 {
                assert!(matches!(started, Err(HarnessError::Session(SessionError::Injected(0)))));
                continue;
            }
            started.unwrap();
            let outcome = crashing.run("s-crash", &CancelToken::new());
            if let Ok(finished) = &outcome {
                assert_eq!(finished, &expected, "{fault:?} at {at}");
                continue;
            }
            assert!(
                matches!(outcome, Err(HarnessError::Session(SessionError::Injected(_)))),
                "{fault:?} at {at}: {outcome:?}"
            );
            drop(crashing);
            let resumed = env.harness(Reactive::new(series_flow), "diagnoser");
            let state = resumed.state("s-crash").unwrap();
            assert_eq!(state.status(), "running", "{fault:?} at {at}");
            let done = resumed.run("s-crash", &CancelToken::new()).unwrap();
            assert_eq!(done, expected, "{fault:?} at {at}");
            assert!(env.series.load(Ordering::SeqCst) <= 3, "{fault:?} at {at}");
            assert!(env.series.load(Ordering::SeqCst) >= 2, "{fault:?} at {at}");
        }
    }
}

#[test]
fn a_torn_last_line_is_dropped_and_a_damaged_middle_is_refused() {
    let env = Env::new();
    let harness = env.harness(Reactive::new(series_flow), "diagnoser");
    harness.start("s-torn", goal()).unwrap();
    harness.run("s-torn", &CancelToken::new()).unwrap();
    let path = env.sessions_dir().join("s-torn").join("log.jsonl");
    let original = std::fs::read(&path).unwrap();
    let mut torn = original.clone();
    torn.extend_from_slice(b"{\"type\":\"segment\",\"elapsed");
    std::fs::write(&path, &torn).unwrap();
    let opened = env.store().open("s-torn").unwrap();
    assert!(opened.discarded_bytes > 0);
    assert_eq!(std::fs::read(&path).unwrap(), original);
    let mut damaged = original.clone();
    damaged[10] = b'#';
    std::fs::write(&path, &damaged).unwrap();
    assert!(matches!(env.store().open("s-torn"), Err(SessionError::Damaged(_))));
}

#[test]
fn a_state_changing_call_without_a_recorded_outcome_is_never_repeated() {
    let env = Env::new();
    let write_flow = |request: &sysora_harness::ModelRequest, _: usize| {
        if results_in(request) == 0 {
            reply(vec![call("w1", "canary.write", json!({ "target": "volume-a" }))])
        } else {
            finish("f1", "written", &["canary:done"])
        }
    };
    let probe = env.harness(Reactive::new(write_flow), "operator");
    probe.start("s-probe", goal()).unwrap();
    probe.run("s-probe", &CancelToken::new()).unwrap();
    let pending = probe.pending_list(&probe.state("s-probe").unwrap()).pop().unwrap();
    probe
        .resolve(
            "s-probe",
            &[Resolution {
                call: pending.call,
                decision: Decided::Grant(Box::new(approval(
                    &pending.action,
                    "crashnoncevalue12345",
                ))),
            }],
        )
        .unwrap();
    probe.run("s-probe", &CancelToken::new()).unwrap();
    let opened = env.store().open("s-probe").unwrap();
    let total = opened.log.entries_written();
    let done_at = opened
        .entries
        .iter()
        .position(|entry| matches!(entry, Entry::ToolDone { tool, .. } if tool == "canary.write"))
        .unwrap() as u64;
    assert!(done_at < total);
    env.canary.store(0, Ordering::SeqCst);

    let second = Env::new();
    let store = second.store().with_failpoint(Arc::new(FailAt { at: done_at, fault: Fault::Fail }));
    let crashing = second.harness_with(Reactive::new(write_flow), "operator", store, |_| {});
    crashing.start("s-write", goal()).unwrap();
    crashing.run("s-write", &CancelToken::new()).unwrap();
    let pending = crashing.pending_list(&crashing.state("s-write").unwrap()).pop().unwrap();
    crashing
        .resolve(
            "s-write",
            &[Resolution {
                call: pending.call,
                decision: Decided::Grant(Box::new(approval(
                    &pending.action,
                    "writecrashnonce12345",
                ))),
            }],
        )
        .unwrap();
    let crashed = crashing.run("s-write", &CancelToken::new());
    assert!(
        matches!(crashed, Err(HarnessError::Session(SessionError::Injected(_)))),
        "{crashed:?}"
    );
    assert_eq!(second.canary.load(Ordering::SeqCst), 1);
    drop(crashing);
    let resumed = second.harness(Reactive::new(write_flow), "operator");
    let outcome = resumed.run("s-write", &CancelToken::new()).unwrap();
    assert!(matches!(outcome, Outcome::Escalated(_)), "{outcome:?}");
    assert_eq!(second.canary.load(Ordering::SeqCst), 1);
}
