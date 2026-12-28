#![allow(clippy::unwrap_used, clippy::panic, clippy::cast_possible_truncation)]

mod common;

use std::process::{Child, Command, Stdio};

use serde_json::{Value, json};
use sysora_executor::{ExecutorError, Outcome, Refusal, Verdict};

use common::{Fixed, World, now, operator, request, through_approval, with_authority};

struct Sleeper(Child);

impl Drop for Sleeper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start_child() -> Sleeper {
    Sleeper(Command::new("sleep").arg("60").stdin(Stdio::null()).spawn().unwrap())
}

fn identity(pid: u32) -> (u64, String) {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let rest = stat.rsplit_once(')').unwrap().1;
    let ticks: u64 = rest.split_whitespace().nth(19).unwrap().parse().unwrap();
    let cgroup = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap();
    let path = cgroup.lines().find_map(|line| line.strip_prefix("0::")).unwrap();
    (ticks, path.trim_start_matches('/').to_owned())
}

fn params(pid: u32) -> Value {
    let (start, cgroup) = identity(pid);
    json!({ "cgroup": cgroup, "pid": pid, "start_time": start, "wait_ms": 3000 })
}

fn alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|text| {
            text.rsplit_once(')').map(|(_, rest)| rest.trim_start().starts_with(['S', 'R', 'D']))
        })
        .unwrap_or(false)
}

#[test]
fn a_dry_run_names_the_process_and_sends_nothing() {
    let world = World::new();
    let (mut executor, _) = world.start();
    let child = start_child();
    let pid = child.0.id();
    let ask = request("process.terminate", params(pid), operator(), "operator").dry_run();
    let Outcome::DryRun { plan, .. } = executor.run(&ask, now()).unwrap() else { panic!() };
    assert_eq!(plan.changes[0].target, format!("process {pid}"));
    assert!(alive(pid));
}

#[test]
fn the_process_ends_only_after_a_human_approval_and_the_effect_is_verified() {
    let world = World::new();
    let (mut executor, _) = world.start();
    let child = start_child();
    let pid = child.0.id();
    let ask = request("process.terminate", params(pid), operator(), "operator");
    let Outcome::NeedsApproval { .. } = executor.run(&ask, now()).unwrap() else { panic!() };
    assert!(alive(pid));
    let Outcome::Applied(done) = through_approval(&mut executor, ask, "terminatenonce12345", now())
    else {
        panic!()
    };
    assert!(done.verification.verified, "{:?}", done.verification);
    assert!(!alive(pid));
    let id = done.record.unwrap();
    let error = executor.rollback(&id, &operator(), "operator", now()).unwrap_err();
    assert!(matches!(error, ExecutorError::Refused(Refusal::NotReversible(_))), "{error:?}");
}

#[test]
fn an_allowing_authority_still_cannot_skip_the_approval_of_an_irreversible_action() {
    let world = World::new();
    let mut executor = with_authority(&world, Box::new(Fixed(Ok(Verdict::Allow))));
    let child = start_child();
    let pid = child.0.id();
    let ask = request("process.terminate", params(pid), operator(), "operator");
    let outcome = executor.run(&ask, now()).unwrap();
    assert!(matches!(outcome, Outcome::NeedsApproval { .. }), "{outcome:?}");
    assert!(alive(pid));
}

#[test]
fn a_pid_that_belongs_to_another_process_is_never_signalled() {
    let world = World::new();
    let mut executor = with_authority(&world, Box::new(Fixed(Ok(Verdict::Allow))));
    let child = start_child();
    let pid = child.0.id();
    let mut wrong_start = params(pid);
    wrong_start["start_time"] = json!(wrong_start["start_time"].as_u64().unwrap() + 1);
    let mut wrong_group = params(pid);
    wrong_group["cgroup"] = json!("system.slice/other.service");
    for bad in [wrong_start, wrong_group] {
        let ask = request("process.terminate", bad, operator(), "operator").dry_run();
        let error = executor.run(&ask, now()).unwrap_err();
        assert!(matches!(error, ExecutorError::Refused(Refusal::Action(_))), "{error:?}");
    }
    assert!(alive(pid));
}

#[test]
fn the_executor_never_terminates_itself_init_or_a_missing_process() {
    let world = World::new();
    let mut executor = with_authority(&world, Box::new(Fixed(Ok(Verdict::Allow))));
    let own = std::process::id();
    for pid in [own, 1, 2, 4_000_000] {
        let mut bad = params(own);
        bad["pid"] = json!(pid);
        let ask = request("process.terminate", bad, operator(), "operator").dry_run();
        let error = executor.run(&ask, now()).unwrap_err();
        assert!(matches!(error, ExecutorError::Refused(_)), "{pid}: {error:?}");
    }
}

#[test]
fn a_process_that_ignores_the_signal_is_reported_as_still_running() {
    let world = World::new();
    let mut executor = with_authority(&world, Box::new(Fixed(Ok(Verdict::Allow))));
    let mut child = Command::new("sh")
        .args(["-c", "trap '' TERM; while :; do sleep 1; done"])
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let mut ask_params = params(pid);
    ask_params["wait_ms"] = json!(300);
    let ask = request("process.terminate", ask_params, operator(), "operator");
    let outcome = through_approval(&mut executor, ask, "ignoresignalnonce12", now());
    let Outcome::Applied(done) = outcome else { panic!() };
    assert!(!done.verification.verified, "{:?}", done.verification);
    assert!(done.rolled_back.is_none());
    child.kill().unwrap();
    child.wait().unwrap();
}
