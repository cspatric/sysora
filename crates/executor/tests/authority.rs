#![allow(clippy::unwrap_used, clippy::panic, clippy::cast_possible_truncation)]

mod common;

use sysora_executor::{AuthorityError, Catalog, Executor, ExecutorError, Refusal, Verdict};

use common::{Fixed, World, chain_verifies, kinds, memory, now, request, steward, with_authority};

#[test]
fn an_unreachable_authority_means_refusal_and_nothing_changes() {
    let world = World::new();
    let authority = Fixed(Err(AuthorityError::Unreachable("no route".to_owned())));
    let mut executor = with_authority(&world, Box::new(authority));
    for dry in [false, true] {
        let mut ask = request("cgroup.memory_high", memory(52_428_800), steward(), "steward");
        ask.dry_run = dry;
        let error = executor.run(&ask, now()).unwrap_err();
        assert!(
            matches!(error, ExecutorError::Refused(Refusal::AuthorityUnavailable(_))),
            "{error:?}"
        );
    }
    assert_eq!(world.file("memory.high"), "max");
    assert!(kinds(&world).iter().any(|kind| kind == "action_refused"));
}

#[test]
fn a_malformed_answer_is_a_refusal_too() {
    let world = World::new();
    let authority = Fixed(Err(AuthorityError::Malformed("garbled".to_owned())));
    let mut executor = with_authority(&world, Box::new(authority));
    let ask = request("cgroup.memory_high", memory(52_428_800), steward(), "steward");
    assert!(matches!(
        executor.run(&ask, now()).unwrap_err(),
        ExecutorError::Refused(Refusal::AuthorityUnavailable(_))
    ));
    assert_eq!(world.file("memory.high"), "max");
}

#[test]
fn a_denying_authority_is_final_even_for_a_rollback() {
    let world = World::new();
    let (mut executor, key) = world.start();
    let done = executor
        .run(&request("cgroup.memory_high", memory(52_428_800), steward(), "steward"), now())
        .unwrap();
    let sysora_executor::Outcome::Applied(done) = done else { panic!() };
    let id = done.record.unwrap();
    drop(executor);
    let mut denied = Executor::open(
        &world.config(),
        Catalog::builtin(),
        Box::new(Fixed(Ok(Verdict::Deny("closed for the night".to_owned())))),
    )
    .unwrap();
    let error = denied.rollback(&id, &steward(), "steward", now()).unwrap_err();
    assert!(matches!(error, ExecutorError::Refused(Refusal::Denied(_))), "{error:?}");
    assert_eq!(world.file("memory.high"), "52428800");
    drop(denied);
    assert!(chain_verifies(&world, &key));
}

#[test]
fn without_a_policy_nothing_runs() {
    let world = World::new();
    let resolver = std::sync::Arc::new(sysora_policy::FsResolver);
    let engine = std::sync::Arc::new(sysora_policy::Engine::fixed(
        sysora_policy::Policy::deny_all(),
        resolver,
    ));
    let authority = sysora_executor::PolicyAuthority::new(engine);
    let mut executor = with_authority(&world, Box::new(authority));
    let ask = request("cgroup.memory_high", memory(52_428_800), steward(), "steward");
    assert!(matches!(
        executor.run(&ask, now()).unwrap_err(),
        ExecutorError::Refused(Refusal::Denied(_))
    ));
}

#[test]
fn the_catalog_holds_four_actions_and_no_cache_dropping() {
    let names = Catalog::builtin().names();
    assert_eq!(
        names,
        ["cgroup.cpu_max", "cgroup.io_max", "cgroup.memory_high", "process.terminate"]
    );
    assert!(Catalog::empty().is_empty());
}

#[test]
fn an_empty_catalog_refuses_every_action() {
    let world = World::new();
    let (mut executor, _) =
        Executor::initialize(&world.config(), Catalog::empty(), world.authority(), now()).unwrap();
    let ask = request("cgroup.memory_high", memory(52_428_800), steward(), "steward");
    assert!(matches!(
        executor.run(&ask, now()).unwrap_err(),
        ExecutorError::Refused(Refusal::UnknownAction(_))
    ));
}
