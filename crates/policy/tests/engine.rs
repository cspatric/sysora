#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

use serde_json::json;
use sysora_audit::{Digest, Event, PolicyOutcome};
use sysora_policy::{
    Decision, DenyReason, Engine, FsResolver, PolicyStore, RateLedger, Request, Trust,
};
use sysora_tool::RiskClass;

use common::{SAMPLE, at, now, request, resolver, series};

struct Fixture {
    _dir: tempfile::TempDir,
    base: PathBuf,
    file: PathBuf,
}

impl Fixture {
    fn new(text: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
        let base = fs::canonicalize(dir.path()).unwrap().join("etc");
        fs::create_dir(&base).unwrap();
        fs::set_permissions(&base, fs::Permissions::from_mode(0o755)).unwrap();
        let file = base.join("policy.toml");
        let fixture = Self { _dir: dir, base, file };
        fixture.write(text);
        fixture
    }

    fn write(&self, text: &str) {
        let temporary = self.base.join("policy.toml.new");
        fs::write(&temporary, text).unwrap();
        fs::set_permissions(&temporary, fs::Permissions::from_mode(0o644)).unwrap();
        fs::rename(&temporary, &self.file).unwrap();
    }

    fn store(&self) -> Arc<PolicyStore> {
        Arc::new(PolicyStore::new(
            self.file.clone(),
            Trust::current_user_allowed().anchored_at(&self.base),
            Arc::new(resolver()),
        ))
    }
}

fn digest_of(text: &str) -> Digest {
    Digest::of(text.as_bytes())
}

#[test]
fn an_engine_can_hold_a_policy_that_was_built_in_memory() {
    let engine = Engine::fixed(common::sample(), Arc::new(resolver()));
    assert!(engine.store().path().is_none());
    assert!(
        engine.authorize(series("diagnoser", "mem.used_percent")).evaluation.decision.is_allow()
    );
    let report = engine.reload(now());
    assert_eq!(report.outcome, PolicyOutcome::Reloaded);
    assert_eq!(report.policy, Some(digest_of(SAMPLE)));
    assert_eq!(report.rules, 9);
    assert!(
        engine.authorize(series("diagnoser", "mem.used_percent")).evaluation.decision.is_allow()
    );
}

#[test]
fn the_first_load_reports_loaded_and_later_ones_reloaded() {
    let fixture = Fixture::new(SAMPLE);
    let store = fixture.store();
    assert!(store.current().is_deny_all());
    let first = store.reload(now());
    assert_eq!(first.outcome, PolicyOutcome::Loaded);
    assert_eq!(first.policy, Some(digest_of(SAMPLE)));
    assert_eq!(first.rules, 9);
    assert_eq!(first.reason, None);
    assert!(!store.current().is_deny_all());
    let second = store.reload(now());
    assert_eq!(second.outcome, PolicyOutcome::Reloaded);
    assert_eq!(second.policy, first.policy);
}

#[test]
fn an_invalid_file_keeps_the_last_valid_policy_and_says_so() {
    let fixture = Fixture::new(SAMPLE);
    let store = fixture.store();
    store.reload(now());
    fixture.write("version = 1\nthis is not toml");
    let report = store.reload(now());
    assert_eq!(report.outcome, PolicyOutcome::KeptPrevious);
    assert_eq!(report.policy, Some(digest_of(SAMPLE)));
    assert_eq!(report.rules, 9);
    assert!(report.reason.unwrap().contains("TOML"));
    assert_eq!(store.current().hash(), Some(digest_of(SAMPLE)));
}

#[test]
fn a_file_that_others_can_write_keeps_the_last_valid_policy() {
    let fixture = Fixture::new(SAMPLE);
    let store = fixture.store();
    store.reload(now());
    fs::set_permissions(&fixture.file, fs::Permissions::from_mode(0o666)).unwrap();
    let report = store.reload(now());
    assert_eq!(report.outcome, PolicyOutcome::KeptPrevious);
    assert!(report.reason.unwrap().contains("written"));
    assert_eq!(store.current().hash(), Some(digest_of(SAMPLE)));
}

#[test]
fn deleting_the_file_removes_the_authority() {
    let fixture = Fixture::new(SAMPLE);
    let store = fixture.store();
    store.reload(now());
    fs::remove_file(&fixture.file).unwrap();
    let report = store.reload(now());
    assert_eq!(report.outcome, PolicyOutcome::Missing);
    assert_eq!(report.policy, None);
    assert_eq!(report.rules, 0);
    assert!(store.current().is_deny_all());
    fixture.write(SAMPLE);
    assert_eq!(store.reload(now()).outcome, PolicyOutcome::Loaded);
}

#[test]
fn a_start_with_no_valid_policy_denies_everything() {
    let fixture = Fixture::new("version = 1\nowner = true\n");
    let store = fixture.store();
    let report = store.reload(now());
    assert_eq!(report.outcome, PolicyOutcome::Rejected);
    assert_eq!(report.policy, None);
    assert!(store.current().is_deny_all());
    fs::remove_file(&fixture.file).unwrap();
    assert_eq!(store.reload(now()).outcome, PolicyOutcome::Missing);
}

#[test]
fn a_file_that_is_not_utf8_is_rejected() {
    let fixture = Fixture::new("");
    fs::write(&fixture.file, [0xff, 0xfe, 0x00]).unwrap();
    fs::set_permissions(&fixture.file, fs::Permissions::from_mode(0o644)).unwrap();
    let report = fixture.store().reload(now());
    assert_eq!(report.outcome, PolicyOutcome::Rejected);
    assert!(report.reason.unwrap().contains("UTF-8"));
}

#[test]
fn a_report_becomes_the_audit_event() {
    let fixture = Fixture::new(SAMPLE);
    let event = fixture.store().reload(now()).into_event();
    assert_eq!(event.kind(), "policy_loaded");
    match event {
        Event::PolicyLoaded { policy, outcome, rules, reason } => {
            assert_eq!(policy, Some(digest_of(SAMPLE)));
            assert_eq!(outcome, PolicyOutcome::Loaded);
            assert_eq!(rules, 9);
            assert_eq!(reason, None);
        }
        other => panic!("unexpected event {other:?}"),
    }
}

#[test]
fn the_engine_decides_with_the_policy_in_force_and_reports_its_hash() {
    let fixture = Fixture::new(SAMPLE);
    let engine = Engine::new(fixture.store());
    let before = engine.authorize(series("diagnoser", "mem.used_percent"));
    assert_eq!(before.policy, None);
    assert!(matches!(
        before.evaluation.decision,
        Decision::Deny { reason: DenyReason::NoPolicy, .. }
    ));
    engine.reload(now());
    let after = engine.authorize(series("diagnoser", "mem.used_percent"));
    assert_eq!(after.policy, Some(digest_of(SAMPLE)));
    assert!(after.evaluation.decision.is_allow());
    fs::remove_file(&fixture.file).unwrap();
    engine.reload(now());
    let gone = engine.authorize(series("diagnoser", "mem.used_percent"));
    assert!(matches!(
        gone.evaluation.decision,
        Decision::Deny { reason: DenyReason::NoPolicy, .. }
    ));
}

#[test]
fn allowed_calls_use_up_the_rate_limit_and_denied_calls_do_not() {
    let fixture = Fixture::new(SAMPLE);
    let engine = Engine::new(fixture.store());
    engine.reload(now());
    for _ in 0..3 {
        let denied = engine.authorize(series("diagnoser", "disk.used_percent"));
        assert!(denied.evaluation.decision.is_deny());
    }
    for attempt in 0..5 {
        let allowed = engine.authorize(series("diagnoser", "mem.used_percent"));
        assert!(allowed.evaluation.decision.is_allow(), "attempt {attempt}");
    }
    let sixth = engine.authorize(series("diagnoser", "mem.used_percent"));
    assert_eq!(
        sixth.evaluation.decision,
        Decision::Deny { reason: DenyReason::RateLimited, rule: Some("read-series".to_owned()) }
    );
    let mut later = series("diagnoser", "mem.used_percent");
    later.at = at("2026-12-18T10:31:30Z");
    assert!(engine.authorize(later).evaluation.decision.is_allow());
}

#[test]
fn a_call_that_waits_for_approval_does_not_use_the_limit_until_it_runs() {
    let text = "version = 1\n[roles.a]\nceiling = \"write-host\"\nautonomy = \"approve\"\n[[allow]]\nid = \"w\"\nroles = [\"a\"]\ntool = \"x.act\"\nexpires = 2027-06-30T00:00:00Z\nunlisted_arguments = \"allow\"\nrate = { calls = 1, per = \"1h\" }\n";
    let fixture = Fixture::new(text);
    let engine = Engine::new(fixture.store());
    engine.reload(now());
    let call = request("a", "x.act", RiskClass::WriteHost, json!({}));
    for _ in 0..3 {
        assert!(matches!(
            engine.authorize(call.clone()).evaluation.decision,
            Decision::NeedsApproval { .. }
        ));
    }
    assert!(engine.authorize(call.clone().approved()).evaluation.decision.is_allow());
    assert!(matches!(
        engine.authorize(call.approved()).evaluation.decision,
        Decision::Deny { reason: DenyReason::RateLimited, .. }
    ));
}

#[test]
fn the_rate_limit_holds_across_threads() {
    let fixture = Fixture::new(SAMPLE);
    let engine = Arc::new(Engine::new(fixture.store()));
    engine.reload(now());
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let engine = Arc::clone(&engine);
            thread::spawn(move || {
                (0..10)
                    .filter(|_| {
                        engine
                            .authorize(series("diagnoser", "mem.used_percent"))
                            .evaluation
                            .decision
                            .is_allow()
                    })
                    .count()
            })
        })
        .collect();
    let allowed: usize = handles.into_iter().map(|handle| handle.join().unwrap()).sum();
    assert_eq!(allowed, 5);
}

#[test]
fn a_reload_keeps_the_usage_of_rules_that_remain_and_drops_the_rest() {
    let fixture = Fixture::new(SAMPLE);
    let engine = Engine::new(fixture.store());
    engine.reload(now());
    for _ in 0..2 {
        engine.authorize(series("diagnoser", "mem.used_percent"));
    }
    assert_eq!(engine.ledger_entries()["read-series"].len(), 2);
    engine.reload(now());
    assert_eq!(engine.ledger_entries()["read-series"].len(), 2);
    fixture.write(&SAMPLE.replace("rate = { calls = 5, per = \"1m\" }\n", ""));
    engine.reload(now());
    assert_eq!(engine.ledger_entries().len(), 0);
}

#[test]
fn a_ledger_restored_from_disk_still_limits_calls() {
    let fixture = Fixture::new(SAMPLE);
    let engine = Engine::new(fixture.store());
    engine.reload(now());
    let limit = engine.store().current().rule("read-series").unwrap().rate.unwrap();
    let mut ledger = RateLedger::new();
    for _ in 0..5 {
        ledger.record("read-series", &limit, now());
    }
    ledger.record("gone-rule", &limit, now());
    engine.restore_ledger(ledger);
    assert!(!engine.ledger_entries().contains_key("gone-rule"));
    let decision = engine.authorize(series("diagnoser", "mem.used_percent")).evaluation.decision;
    assert!(matches!(decision, Decision::Deny { reason: DenyReason::RateLimited, .. }));
}

fn real_tree() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir_all(base.join("data/inner")).unwrap();
    fs::create_dir_all(base.join("secret")).unwrap();
    fs::write(base.join("data/inner/file"), b"x").unwrap();
    fs::write(base.join("secret/file"), b"x").unwrap();
    symlink(base.join("secret"), base.join("data/escape")).unwrap();
    (dir, base)
}

fn file_policy(root: &Path) -> String {
    format!(
        "version = 1\n[roles.a]\nceiling = \"read\"\nautonomy = \"observe\"\n[[allow]]\nid = \"files\"\nroles = [\"a\"]\ntool = \"files.read\"\nexpires = 2027-06-30T00:00:00Z\narguments.path = {{ path_prefix = [\"{}\"] }}\n",
        root.display()
    )
}

#[test]
fn paths_are_checked_after_following_symbolic_links_and_dot_dot_on_a_real_tree() {
    let (_tree, base) = real_tree();
    let text = file_policy(&base.join("data"));
    let policy = sysora_policy::Policy::parse(&text, now(), &FsResolver).unwrap();
    assert_eq!(policy.warnings(), []);
    let fixture = Fixture::new(&text);
    let store = Arc::new(PolicyStore::new(
        fixture.file.clone(),
        Trust::current_user_allowed().anchored_at(&fixture.base),
        Arc::new(FsResolver),
    ));
    let engine = Engine::new(store);
    engine.reload(now());
    let decide = |path: String| -> Decision {
        let call: Request = request("a", "files.read", RiskClass::Read, json!({ "path": path }));
        engine.authorize(call).evaluation.decision
    };
    assert!(decide(format!("{}/data/inner/file", base.display())).is_allow());
    assert!(decide(format!("{}/data/inner/new-file", base.display())).is_allow());
    assert!(decide(format!("{}/data/inner/../inner/file", base.display())).is_allow());
    assert!(decide(format!("{}/data/escape/file", base.display())).is_deny());
    assert!(decide(format!("{}/data/../secret/file", base.display())).is_deny());
    assert!(decide(format!("{}/secret/file", base.display())).is_deny());
    assert!(decide(format!("{}/data/inner/missing/deeper", base.display())).is_deny());
    assert!(decide("relative/path".to_owned()).is_deny());
}
