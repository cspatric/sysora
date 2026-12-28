#![allow(clippy::unwrap_used, clippy::panic, clippy::cast_possible_truncation)]

mod common;

use serde_json::json;
use sysora_executor::{ExecutorError, Outcome, Refusal, Restored};

use common::{CGROUP, World, kinds, later, now, operator, request, steward, through_approval};

fn cpu(quota: u64) -> serde_json::Value {
    json!({ "cgroup": CGROUP, "quota_us": quota })
}

fn done(outcome: Outcome) -> Box<sysora_executor::Applied> {
    match outcome {
        Outcome::Applied(applied) => applied,
        other => panic!("{other:?}"),
    }
}

#[test]
fn cpu_max_is_set_verified_and_restored_verbatim() {
    let world = World::new();
    let (mut executor, _) = world.start();
    let applied = done(
        executor.run(&request("cgroup.cpu_max", cpu(50_000), steward(), "steward"), now()).unwrap(),
    );
    assert!(applied.verification.verified);
    assert_eq!(world.file("cpu.max"), "50000 100000");
    let undone =
        executor.rollback(&applied.record.unwrap(), &steward(), "steward", later(30)).unwrap();
    assert_eq!(undone.restoration.restored, Restored::Yes);
    assert_eq!(world.file("cpu.max"), "max 100000");
}

#[test]
fn cpu_max_takes_an_explicit_period_and_refuses_values_outside_the_bounds() {
    let world = World::new();
    let (mut executor, _) = world.start();
    let params = json!({ "cgroup": CGROUP, "quota_us": 20_000, "period_us": 50_000 });
    let outcome = executor
        .run(&request("cgroup.cpu_max", params, operator(), "operator").dry_run(), now())
        .unwrap();
    let Outcome::DryRun { plan, .. } = outcome else { panic!() };
    assert_eq!(plan.changes[0].after, "20000 50000");
    let too_small = json!({ "cgroup": CGROUP, "quota_us": 1 });
    let too_long = json!({ "cgroup": CGROUP, "quota_us": 5000, "period_us": 2_000_000 });
    for bad in [too_small, too_long] {
        let error =
            executor.run(&request("cgroup.cpu_max", bad, steward(), "steward"), now()).unwrap_err();
        assert!(matches!(error, ExecutorError::Refused(Refusal::Parameters(_))), "{error:?}");
    }
    assert_eq!(world.file("cpu.max"), "max 100000");
}

#[test]
fn the_rate_limit_of_the_rule_holds_and_survives_a_restart() {
    let world = World::new();
    {
        let (mut executor, _) = world.start();
        for (index, quota) in [40_000_u64, 45_000].into_iter().enumerate() {
            let at = later(index as u64 * 10);
            done(
                executor
                    .run(&request("cgroup.cpu_max", cpu(quota), steward(), "steward"), at)
                    .unwrap(),
            );
        }
        let third = executor
            .run(&request("cgroup.cpu_max", cpu(55_000), steward(), "steward"), later(30))
            .unwrap_err();
        assert!(matches!(third, ExecutorError::Refused(Refusal::Denied(_))), "{third:?}");
    }
    let mut reopened = world.reopen();
    let after_restart = reopened
        .run(&request("cgroup.cpu_max", cpu(60_000), steward(), "steward"), later(40))
        .unwrap_err();
    assert!(
        matches!(after_restart, ExecutorError::Refused(Refusal::Denied(_))),
        "{after_restart:?}"
    );
    assert_eq!(world.file("cpu.max"), "45000 100000");
}

fn io(device: &str, extra: &serde_json::Value) -> serde_json::Value {
    let mut params = json!({ "cgroup": CGROUP, "device": device });
    for (key, value) in extra.as_object().unwrap() {
        params[key] = value.clone();
    }
    params
}

#[test]
fn io_max_adds_a_device_limit_and_rollback_removes_it() {
    let world = World::new();
    world.set("io.max", "");
    let (mut executor, _) = world.start();
    let params = io("8:0", &json!({ "wbps": 2_097_152 }));
    let ask = request("cgroup.io_max", params, operator(), "operator");
    let applied = done(through_approval(&mut executor, ask, "iomaxnonce1234567", now()));
    assert!(applied.verification.verified, "{:?}", applied.verification);
    let text = world.file("io.max");
    assert!(text.contains("8:0 rbps=max wbps=2097152 riops=max wiops=max"), "{text}");
    let undone =
        executor.rollback(&applied.record.unwrap(), &operator(), "operator", later(30)).unwrap();
    assert_eq!(undone.restoration.restored, Restored::Yes);
    let text = world.file("io.max");
    assert!(text.contains("8:0 rbps=max wbps=max riops=max wiops=max"), "{text}");
}

#[test]
fn io_max_restores_the_previous_limits_of_a_device_that_had_some() {
    let world = World::new();
    world.set("io.max", "8:0 rbps=5000 wbps=max riops=max wiops=300\n");
    let (mut executor, _) = world.start();
    let params = io("8:0", &json!({ "rbps": 9000, "riops": 700 }));
    let ask = request("cgroup.io_max", params, operator(), "operator");
    let applied = done(through_approval(&mut executor, ask, "iorestorenonce12345", now()));
    assert_eq!(applied.plan.changes[0].after, "8:0 rbps=9000 wbps=max riops=700 wiops=300");
    executor.rollback(&applied.record.unwrap(), &operator(), "operator", later(30)).unwrap();
    assert_eq!(world.file("io.max"), "8:0 rbps=5000 wbps=max riops=max wiops=300");
}

#[test]
fn io_max_refuses_a_bad_device_and_a_call_without_any_limit() {
    let world = World::new();
    let (mut executor, _) = world.start();
    for params in [
        io("8:0", &json!({})),
        io("sda", &json!({ "rbps": 10 })),
        io("8:0 rbps=1", &json!({ "rbps": 10 })),
        io("8:0", &json!({ "rbps": 0 })),
    ] {
        let ask = request("cgroup.io_max", params, operator(), "operator").dry_run();
        assert!(matches!(executor.run(&ask, now()).unwrap_err(), ExecutorError::Refused(_)));
    }
    assert!(kinds(&world).iter().any(|kind| kind == "action_refused"));
}
