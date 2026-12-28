#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use sysora_audit::{Actor, Digest, Key};
use sysora_executor::{
    ActionRequest, Answer, AuthRequest, Authority, AuthorityError, Catalog, Executor,
    ExecutorConfig, PolicyAuthority, Roots, Verdict,
};
use sysora_policy::{Engine, FsResolver, Policy, parse_utc};
use sysora_telemetry::Timestamp;
use sysora_tool::Approval;

pub const POLICY: &str = include_str!("../data/policy.toml");
pub const NOW: &str = "2026-12-18T10:30:00Z";
pub const CGROUP: &str = "system.slice/app.service";

pub fn now() -> Timestamp {
    parse_utc(NOW).unwrap()
}

pub fn later(seconds: u64) -> Timestamp {
    Timestamp::from_unix_millis(now().as_unix_millis() + seconds * 1_000)
}

pub struct World {
    pub base: tempfile::TempDir,
    pub root: PathBuf,
    pub dir: PathBuf,
}

impl World {
    pub fn new() -> Self {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("cgroup");
        let group = root.join(CGROUP);
        fs::create_dir_all(&group).unwrap();
        fs::write(group.join("memory.high"), "max\n").unwrap();
        fs::write(group.join("memory.current"), "73400320\n").unwrap();
        fs::write(group.join("cpu.max"), "max 100000\n").unwrap();
        fs::write(group.join("io.max"), "").unwrap();
        let dir = base.path().join("executor");
        Self { base, root, dir }
    }

    pub fn group(&self) -> PathBuf {
        self.root.join(CGROUP)
    }

    pub fn file(&self, name: &str) -> String {
        fs::read_to_string(self.group().join(name)).unwrap().trim().to_owned()
    }

    pub fn set(&self, name: &str, text: &str) {
        fs::write(self.group().join(name), text).unwrap();
    }

    pub fn config(&self) -> ExecutorConfig {
        let mut config = ExecutorConfig::new(&self.dir);
        config.roots = Roots { cgroup: self.root.clone(), proc: PathBuf::from("/proc") };
        config.audit.sync = sysora_audit::SyncMode::Never;
        config
    }

    pub fn authority(&self) -> Box<dyn Authority> {
        Box::new(self.policy_authority(POLICY))
    }

    pub fn policy_authority(&self, text: &str) -> PolicyAuthority {
        let resolver = Arc::new(FsResolver);
        let policy = Policy::parse(text, now(), resolver.as_ref()).unwrap();
        let engine = Arc::new(Engine::fixed(policy, resolver));
        PolicyAuthority::with_ledger(engine, self.dir.join("rate.json")).unwrap()
    }

    pub fn start(&self) -> (Executor, Key) {
        Executor::initialize(&self.config(), Catalog::builtin(), self.authority(), now()).unwrap()
    }

    pub fn reopen(&self) -> Executor {
        Executor::open(&self.config(), Catalog::builtin(), self.authority()).unwrap()
    }
}

pub fn steward() -> Actor {
    Actor::agent("steward-1")
}

pub fn operator() -> Actor {
    Actor::operator("operator-1")
}

pub fn request(action: &str, params: Value, actor: Actor, role: &str) -> ActionRequest {
    ActionRequest::new(action, params, actor, role)
}

pub fn memory(bytes: u64) -> Value {
    json!({ "cgroup": CGROUP, "bytes": bytes })
}

pub fn approval(hash: &Digest, nonce: &str, at: Timestamp, lifetime_seconds: u64) -> Approval {
    Approval {
        id: format!("approval-{nonce}"),
        action: *hash,
        nonce: nonce.to_owned(),
        approver: "operator-1".to_owned(),
        granted_at: at,
        expires_at: Timestamp::from_unix_millis(at.as_unix_millis() + lifetime_seconds * 1_000),
    }
}

pub struct Fixed(pub Result<Verdict, AuthorityError>);

impl Authority for Fixed {
    fn authorize(&self, _request: &AuthRequest) -> Result<Answer, AuthorityError> {
        match &self.0 {
            Ok(verdict) => Ok(Answer { verdict: verdict.clone(), rule: None, policy: None }),
            Err(error) => Err(match error {
                AuthorityError::Unreachable(text) => AuthorityError::Unreachable(text.clone()),
                AuthorityError::Malformed(text) => AuthorityError::Malformed(text.clone()),
            }),
        }
    }
}

pub fn with_authority(world: &World, authority: Box<dyn Authority>) -> Executor {
    Executor::initialize(&world.config(), Catalog::builtin(), authority, now()).unwrap().0
}

pub fn path_of(base: &Path, name: &str) -> PathBuf {
    base.join(name)
}

pub fn kinds(world: &World) -> Vec<String> {
    let filter = sysora_audit::Filter { last: 1000, ..sysora_audit::Filter::default() };
    sysora_audit::read_entries(&world.dir.join("audit"), &filter)
        .unwrap()
        .entries
        .iter()
        .map(|entry| entry.kind().to_owned())
        .collect()
}

pub fn chain_verifies(world: &World, key: &Key) -> bool {
    let report = sysora_audit::verify(
        &world.dir.join("audit"),
        key,
        &sysora_audit::VerifyOptions::default(),
    )
    .unwrap();
    report.outcome == sysora_audit::Outcome::Verified
}

pub fn through_approval(
    executor: &mut Executor,
    ask: ActionRequest,
    nonce: &str,
    at: Timestamp,
) -> sysora_executor::Outcome {
    let sysora_executor::Outcome::NeedsApproval { hash, .. } = executor.run(&ask, at).unwrap()
    else {
        panic!("an approval should have been asked for")
    };
    executor.run(&ask.approved_by(approval(&hash, nonce, at, 600)), at).unwrap()
}
