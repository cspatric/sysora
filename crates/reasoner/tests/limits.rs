#![allow(clippy::unwrap_used)]

mod support;

use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;
use sysora_provider::{ErrorKind, FinishReason, Limits, ProviderError};
use sysora_reasoner::{Reason, Role, SessionLimits, Status};
use sysora_tool::CancelToken;

use support::{Scenario, call, finish, good_proposal, run, run_with_cancel, text, unreachable};

fn loops(index: usize) -> sysora_provider::Response {
    let probes = ["host_memory", "host_limits", "disk_activity", "host_pressure"];
    call(index, "probe.run", &json!({"probe": probes[index % probes.len()]}))
}

fn scenario_with(limits: SessionLimits) -> Scenario {
    let mut scenario = Scenario::new();
    scenario.role = Role { limits, ..Role::reasoner() };
    scenario
}

#[test]
fn the_token_budget_ends_the_session_with_an_escalation_that_says_what_was_spent() {
    let scenario = scenario_with(SessionLimits { tokens: 600, ..SessionLimits::default() });
    let outcome = run(scenario, |_, index, _| Ok(loops(index)));
    let escalation = outcome.report.escalation.as_ref().unwrap();
    assert_eq!(escalation.reason, Reason::BudgetTokens);
    assert!(outcome.report.spent.tokens >= 600);
    assert_ne!(escalation.tried.len(), 0);
    assert!(!outcome.report.verified);
}

#[test]
fn the_tool_call_budget_ends_the_session() {
    let scenario = scenario_with(SessionLimits { tool_calls: 2, ..SessionLimits::default() });
    let outcome = run(scenario, |_, index, _| Ok(loops(index)));
    assert_eq!(outcome.report.escalation.as_ref().unwrap().reason, Reason::BudgetToolCalls);
    assert_eq!(outcome.report.spent.tool_calls, 2);
}

#[test]
fn the_step_budget_ends_the_session() {
    let scenario = scenario_with(SessionLimits { steps: 2, ..SessionLimits::default() });
    let outcome = run(scenario, |_, index, _| Ok(loops(index)));
    assert_eq!(outcome.report.escalation.as_ref().unwrap().reason, Reason::BudgetSteps);
}

#[test]
fn the_probe_allowance_is_enforced_on_the_probes_the_model_asks_for() {
    let mut scenario = Scenario::new();
    scenario.role.allowance.max_probes = 1;
    let outcome = run(scenario, |_, index, _| match index {
        0 => Ok(call(index, "probe.run", &json!({"probe": "host_memory"}))),
        1 => Ok(call(index, "probe.run", &json!({"probe": "host_limits"}))),
        _ => Ok(finish(index, &good_proposal())),
    });
    assert_eq!(outcome.report.spent.model_probes, 1);
    assert!(outcome.report.spent.check_probes >= 1);
    assert_eq!(outcome.report.status, Status::Verified, "{}", outcome.report.to_text());
}

#[test]
fn a_model_that_repeats_the_same_call_is_stopped() {
    let outcome = run(Scenario::new(), |_, index, _| {
        Ok(call(index, "probe.run", &json!({"probe": "host_memory"})))
    });
    assert_eq!(outcome.report.escalation.as_ref().unwrap().reason, Reason::RepeatedCalls);
}

#[test]
fn a_provider_that_cannot_be_reached_ends_in_an_escalation_and_never_in_an_empty_success() {
    let outcome = run(Scenario::new(), |_, _, _| Err(unreachable()));
    let escalation = outcome.report.escalation.as_ref().unwrap();
    assert_eq!(escalation.reason, Reason::ModelUnreachable);
    assert!(!outcome.report.verified);
    assert!(outcome.report.diagnosis.is_none());
    assert!(escalation.failures.iter().any(|failure| failure.contains("model unreachable")));
    assert_eq!(outcome.report.exit_code(), 3);
}

#[test]
fn a_provider_that_refuses_to_answer_is_recorded_as_a_refusal() {
    let outcome = run(Scenario::new(), |_, _, _| {
        Err(ProviderError::new(ErrorKind::Filtered, "withheld by the content filter"))
    });
    assert_eq!(outcome.report.escalation.as_ref().unwrap().reason, Reason::ModelRefused);
    assert_eq!(outcome.report.model.refusals, 1);
}

#[test]
fn rejected_credentials_are_a_distinct_reason() {
    let outcome =
        run(Scenario::new(), |_, _, _| Err(ProviderError::new(ErrorKind::Unauthorized, "bad key")));
    assert_eq!(outcome.report.escalation.as_ref().unwrap().reason, Reason::ModelUnauthorized);
}

#[test]
fn an_answer_that_was_cut_off_is_counted_and_never_verified() {
    let outcome = run(Scenario::new(), |_, _, _| {
        let mut cut = text(r#"{"schema":1,"summary":"The control group is at its lim"#);
        cut.finish = FinishReason::Length;
        Ok(cut)
    });
    assert!(outcome.report.model.cutoffs >= 1);
    assert!(!outcome.report.verified);
    assert_eq!(outcome.report.exit_code(), 3);
}

#[test]
fn garbage_replies_end_as_an_invalid_answer() {
    let outcome = run(Scenario::new(), |_, index, _| {
        Ok(text(&format!("\u{fffd}\u{0}\u{7}{{{{ ]]] garbage {index} \u{1f4a5}")))
    });
    assert_eq!(outcome.report.escalation.as_ref().unwrap().reason, Reason::AnswerInvalid);
    assert!(outcome.report.diagnosis.is_none());
}

#[test]
fn an_enormous_reply_is_cut_to_a_bounded_size_and_refused() {
    let outcome = run(Scenario::new(), |_, _, _| Ok(text(&"x".repeat(3 * 1024 * 1024))));
    assert!(outcome.report.model.truncated_replies >= 1);
    assert_eq!(outcome.report.escalation.as_ref().unwrap().reason, Reason::AnswerInvalid);
}

#[test]
fn a_provider_that_never_answers_cannot_hold_the_session_past_its_wall_time() {
    let scenario = scenario_with(SessionLimits { wall_seconds: 1, ..SessionLimits::default() });
    let started = Instant::now();
    let outcome = run(scenario, |_, _, options| {
        let give_up = Instant::now() + Duration::from_secs(20);
        while !options.cancel.is_cancelled() && Instant::now() < give_up {
            thread::sleep(Duration::from_millis(10));
        }
        Err(ProviderError::new(ErrorKind::Cancelled, "cancelled"))
    });
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(outcome.report.escalation.as_ref().unwrap().reason, Reason::BudgetWallTime);
}

#[test]
fn a_provider_that_ignores_its_timeout_is_cut_by_the_wall_time_too() {
    let mut scenario = scenario_with(SessionLimits { wall_seconds: 1, ..SessionLimits::default() });
    scenario.limits = Limits { timeout: Duration::from_secs(60), ..Limits::default() };
    let started = Instant::now();
    let outcome = run(scenario, |_, _, _| {
        thread::sleep(Duration::from_secs(4));
        Ok(text("late"))
    });
    assert!(started.elapsed() < Duration::from_secs(4) + Duration::from_secs(2));
    assert_eq!(outcome.report.escalation.as_ref().unwrap().reason, Reason::BudgetWallTime);
}

#[test]
fn a_timeout_of_the_provider_is_a_typed_unreachable_escalation() {
    let outcome = run(Scenario::new(), |_, _, _| {
        Err(ProviderError::new(ErrorKind::Timeout, "no answer in time"))
    });
    assert_eq!(outcome.report.escalation.as_ref().unwrap().reason, Reason::ModelUnreachable);
}

#[test]
fn cancelling_stops_the_session_at_once_and_says_so() {
    let cancel = CancelToken::new();
    let stopper = cancel.clone();
    let handle = thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        stopper.cancel();
    });
    let started = Instant::now();
    let outcome = run_with_cancel(
        Scenario::new(),
        |_, _, options| {
            let give_up = Instant::now() + Duration::from_secs(20);
            while !options.cancel.is_cancelled() && Instant::now() < give_up {
                thread::sleep(Duration::from_millis(10));
            }
            Err(ProviderError::new(ErrorKind::Cancelled, "cancelled"))
        },
        &cancel,
    );
    handle.join().unwrap();
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(outcome.report.status, Status::Cancelled);
    assert_eq!(outcome.report.exit_code(), 130);
    assert!(!outcome.report.verified);
    assert!(outcome.report.diagnosis.is_none());
}

#[test]
fn a_case_that_does_not_fit_the_context_is_refused_before_anything_is_sent() {
    let mut scenario = Scenario::new();
    scenario.declared.context_window = Some(2_500);
    let outcome = run(scenario, |_, index, _| Ok(finish(index, &good_proposal())));
    assert_eq!(outcome.report.escalation.as_ref().unwrap().reason, Reason::ContextDoesNotFit);
    assert_eq!(outcome.provider.requests().len(), 0);
}
