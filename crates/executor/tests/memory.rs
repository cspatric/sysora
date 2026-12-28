#![allow(clippy::unwrap_used, clippy::panic, clippy::cast_possible_truncation)]

mod common;

use serde_json::json;
use sysora_audit::Digest;
use sysora_executor::{ExecutorError, Outcome, Refusal, Restored};
use sysora_tool::action_digest;

use common::{
    World, approval, chain_verifies, kinds, later, memory, now, operator, request, steward,
};

const TARGET: u64 = 52_428_800;

fn hash_of(params: &serde_json::Value) -> Digest {
    action_digest("remediation", "cgroup.memory_high", params, None)
}

fn applied(outcome: Outcome) -> Box<sysora_executor::Applied> {
    match outcome {
        Outcome::Applied(applied) => applied,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_dry_run_shows_the_change_and_writes_nothing() {
    let world = World::new();
    let (mut executor, _) = world.start();
    let outcome = executor
        .run(&request("cgroup.memory_high", memory(TARGET), steward(), "steward").dry_run(), now())
        .unwrap();
    let Outcome::DryRun { plan, hash, audit } = outcome else { panic!() };
    assert_eq!(plan.changes.len(), 1);
    assert_eq!(plan.changes[0].before, "max");
    assert_eq!(plan.changes[0].after, TARGET.to_string());
    assert_eq!(hash, hash_of(&memory(TARGET)));
    assert!(audit.starts_with("audit:"));
    assert_eq!(world.file("memory.high"), "max");
    assert_eq!(executor.records().unwrap(), []);
}

#[test]
fn a_dry_run_is_idempotent() {
    let world = World::new();
    let (mut executor, _) = world.start();
    let ask = request("cgroup.memory_high", memory(TARGET), steward(), "steward").dry_run();
    let first = executor.run(&ask, now()).unwrap();
    let second = executor.run(&ask, later(1)).unwrap();
    let (Outcome::DryRun { plan: first, .. }, Outcome::DryRun { plan: second, .. }) =
        (first, second)
    else {
        panic!()
    };
    assert_eq!(first, second);
    assert_eq!(world.file("memory.high"), "max");
}

#[test]
fn an_autonomous_role_with_a_never_rule_applies_verifies_and_rolls_back() {
    let world = World::new();
    let (mut executor, key) = world.start();
    let outcome = executor
        .run(&request("cgroup.memory_high", memory(TARGET), steward(), "steward"), now())
        .unwrap();
    let done = applied(outcome);
    assert!(done.verification.verified, "{:?}", done.verification);
    assert!(done.rolled_back.is_none());
    assert_eq!(world.file("memory.high"), TARGET.to_string());
    let id = done.record.clone().unwrap();

    let undone = executor.rollback(&id, &steward(), "steward", later(60)).unwrap();
    assert_eq!(undone.restoration.restored, Restored::Yes);
    assert_eq!(world.file("memory.high"), "max");

    let again = executor.rollback(&id, &steward(), "steward", later(120)).unwrap_err();
    assert!(matches!(again, ExecutorError::Refused(Refusal::AlreadyRolledBack(_))), "{again:?}");

    let kinds = kinds(&world);
    for expected in [
        "action_authorized",
        "action_planned",
        "action_applied",
        "action_verified",
        "action_rolled_back",
        "action_refused",
    ] {
        assert!(kinds.iter().any(|kind| kind == expected), "{expected} missing in {kinds:?}");
    }
    assert!(chain_verifies(&world, &key));
}

#[test]
fn applying_what_is_already_in_place_changes_nothing_and_still_verifies() {
    let world = World::new();
    world.set("memory.high", &format!("{TARGET}\n"));
    let (mut executor, _) = world.start();
    let done = applied(
        executor
            .run(&request("cgroup.memory_high", memory(TARGET), steward(), "steward"), now())
            .unwrap(),
    );
    assert!(done.plan.is_noop());
    assert!(done.record.is_none());
    assert!(done.verification.verified);
}

#[test]
fn an_operator_who_must_approve_gets_a_request_and_nothing_is_written() {
    let world = World::new();
    let (mut executor, _) = world.start();
    let outcome = executor
        .run(&request("cgroup.memory_high", memory(TARGET), operator(), "operator"), now())
        .unwrap();
    let Outcome::NeedsApproval { hash, .. } = outcome else { panic!("{outcome:?}") };
    assert_eq!(hash, hash_of(&memory(TARGET)));
    assert_eq!(world.file("memory.high"), "max");
}

#[test]
fn an_approval_for_the_exact_action_lets_it_run_once() {
    let world = World::new();
    let (mut executor, _) = world.start();
    let hash = hash_of(&memory(TARGET));
    let nonce = "abcdefghijklmnop1234";
    let ask = request("cgroup.memory_high", memory(TARGET), operator(), "operator")
        .approved_by(approval(&hash, nonce, now(), 600));
    let done = applied(executor.run(&ask, now()).unwrap());
    assert!(done.verification.verified);
    assert_eq!(world.file("memory.high"), TARGET.to_string());

    world.set("memory.high", "max\n");
    let replay = executor.run(&ask, later(5)).unwrap_err();
    assert!(matches!(replay, ExecutorError::Refused(Refusal::Approval(_))), "{replay:?}");
    assert_eq!(world.file("memory.high"), "max");
}

#[test]
fn a_spent_approval_stays_spent_after_the_executor_restarts() {
    let world = World::new();
    let hash = hash_of(&memory(TARGET));
    let ask = request("cgroup.memory_high", memory(TARGET), operator(), "operator")
        .approved_by(approval(&hash, "restartnonce123456", now(), 600));
    {
        let (mut executor, _) = world.start();
        applied(executor.run(&ask, now()).unwrap());
    }
    world.set("memory.high", "max\n");
    let mut reopened = world.reopen();
    let replay = reopened.run(&ask, later(5)).unwrap_err();
    assert!(matches!(replay, ExecutorError::Refused(Refusal::Approval(_))), "{replay:?}");
    assert_eq!(world.file("memory.high"), "max");
}

#[test]
fn an_approval_for_other_parameters_or_an_expired_one_is_refused() {
    let world = World::new();
    let (mut executor, _) = world.start();
    let other = hash_of(&memory(TARGET + 4096));
    let wrong = request("cgroup.memory_high", memory(TARGET), operator(), "operator")
        .approved_by(approval(&other, "wrongactionnonce12", now(), 600));
    let error = executor.run(&wrong, now()).unwrap_err();
    assert!(matches!(error, ExecutorError::Refused(Refusal::Approval(_))), "{error:?}");

    let hash = hash_of(&memory(TARGET));
    let expired = request("cgroup.memory_high", memory(TARGET), operator(), "operator")
        .approved_by(approval(&hash, "expirednonce123456", now(), 60));
    let error = executor.run(&expired, later(120)).unwrap_err();
    assert!(matches!(error, ExecutorError::Refused(Refusal::Approval(_))), "{error:?}");
    assert_eq!(world.file("memory.high"), "max");
}

#[test]
fn roles_and_ceilings_of_the_policy_are_enforced() {
    let world = World::new();
    let (mut executor, _) = world.start();
    let planner = request("cgroup.memory_high", memory(TARGET), operator(), "planner");
    let error = executor.run(&planner, now()).unwrap_err();
    assert!(matches!(error, ExecutorError::Refused(Refusal::Denied(_))), "{error:?}");
    let dry = request("cgroup.memory_high", memory(TARGET), operator(), "planner").dry_run();
    assert!(matches!(executor.run(&dry, now()).unwrap(), Outcome::DryRun { .. }));
    let unknown = request("cgroup.memory_high", memory(TARGET), operator(), "ghost");
    assert!(matches!(
        executor.run(&unknown, now()).unwrap_err(),
        ExecutorError::Refused(Refusal::Denied(_))
    ));
    assert_eq!(world.file("memory.high"), "max");
}

#[test]
fn parameters_outside_the_policy_bounds_are_denied() {
    let world = World::new();
    let (mut executor, _) = world.start();
    let too_much = request("cgroup.memory_high", memory(1 << 40), steward(), "steward");
    assert!(matches!(
        executor.run(&too_much, now()).unwrap_err(),
        ExecutorError::Refused(Refusal::Denied(_))
    ));
    assert_eq!(world.file("memory.high"), "max");
}

#[test]
fn parameters_outside_the_schema_never_reach_the_authority() {
    let world = World::new();
    let (mut executor, _) = world.start();
    for params in [
        json!({ "cgroup": "system.slice/app.service", "bytes": 10 }),
        json!({ "cgroup": "system.slice/app.service" }),
        json!({ "cgroup": "system.slice/app.service", "bytes": 2_097_152, "extra": true }),
        json!({ "cgroup": "system.slice/app.service", "bytes": "big" }),
    ] {
        let error = executor
            .run(&request("cgroup.memory_high", params, steward(), "steward"), now())
            .unwrap_err();
        assert!(matches!(error, ExecutorError::Refused(Refusal::Parameters(_))), "{error:?}");
    }
}

#[test]
fn an_unknown_action_is_refused_and_audited() {
    let world = World::new();
    let (mut executor, _) = world.start();
    let error = executor
        .run(&request("system.drop_caches", json!({}), steward(), "steward"), now())
        .unwrap_err();
    assert!(matches!(error, ExecutorError::Refused(Refusal::UnknownAction(_))));
    assert!(kinds(&world).iter().any(|kind| kind == "action_refused"));
}

#[test]
fn a_cgroup_path_cannot_leave_the_root_or_follow_a_link() {
    let world = World::new();
    let (mut executor, _) = world.start();
    for path in
        ["../cgroup", "system.slice/../..", "/etc", "system.slice//app.service", ".hidden", ""]
    {
        let params = json!({ "cgroup": path, "bytes": TARGET });
        let error = executor
            .run(&request("cgroup.memory_high", params, operator(), "operator").dry_run(), now())
            .unwrap_err();
        assert!(matches!(error, ExecutorError::Refused(_)), "{path:?}: {error:?}");
    }
    std::os::unix::fs::symlink("/etc", world.root.join("linked")).unwrap();
    let params = json!({ "cgroup": "linked", "bytes": TARGET });
    let error = executor
        .run(&request("cgroup.memory_high", params, operator(), "operator").dry_run(), now())
        .unwrap_err();
    assert!(matches!(error, ExecutorError::Refused(_)), "{error:?}");
}

#[test]
fn a_missing_control_file_is_a_refusal_and_not_a_creation() {
    let world = World::new();
    std::fs::remove_file(world.group().join("memory.high")).unwrap();
    let (mut executor, _) = world.start();
    let error = executor
        .run(&request("cgroup.memory_high", memory(TARGET), steward(), "steward"), now())
        .unwrap_err();
    assert!(matches!(error, ExecutorError::Refused(Refusal::Action(_))), "{error:?}");
    assert!(!world.group().join("memory.high").exists());
}

#[test]
fn a_failed_verification_is_reported_and_a_failed_rollback_is_never_hidden() {
    let world = World::new();
    let (mut executor, _) = world.start();
    let file = world.group().join("memory.high");
    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink("/dev/null", &file).unwrap();
    let outcome = executor
        .run(&request("cgroup.memory_high", memory(TARGET), steward(), "steward"), now())
        .unwrap();
    let Outcome::Applied(done) = outcome else { panic!() };
    assert!(!done.verification.verified);
    assert_eq!(done.rolled_back.unwrap().restored, Restored::No);
    let record = executor.records().unwrap().pop().unwrap();
    assert!(record.rolled_back_at.is_none());
}

#[test]
fn the_executor_refuses_to_open_without_an_initialised_audit_chain() {
    let world = World::new();
    let error = sysora_executor::Executor::open(
        &world.config(),
        sysora_executor::Catalog::builtin(),
        world.authority(),
    )
    .unwrap_err();
    assert!(matches!(error, ExecutorError::Audit(_)), "{error:?}");
}
