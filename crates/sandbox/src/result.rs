use serde::{Deserialize, Serialize};

use crate::tier::{Backend, Tier};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExitState {
    Exited { code: i32 },
    Signaled { signal: i32 },
    TimedOut,
    SpawnFailed { message: String },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Captured {
    pub text: String,
    pub truncated: bool,
    pub total_bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub user_cpu_ms: u64,
    pub system_cpu_ms: u64,
    pub max_rss_kib: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CgroupUsage {
    pub memory_peak_bytes: Option<u64>,
    pub pids_peak: Option<u64>,
    pub cpu_usec: Option<u64>,
    pub oom_kills: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "detail", rename_all = "snake_case")]
pub enum EnforcementState {
    Enforced,
    Partial(String),
    NotEnforced(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Enforcement {
    pub name: String,
    pub state: EnforcementState,
}

impl Enforcement {
    pub fn enforced(name: &str) -> Self {
        Self { name: name.to_owned(), state: EnforcementState::Enforced }
    }

    pub fn partial(name: &str, detail: impl Into<String>) -> Self {
        Self { name: name.to_owned(), state: EnforcementState::Partial(detail.into()) }
    }

    pub fn not_enforced(name: &str, reason: impl Into<String>) -> Self {
        Self { name: name.to_owned(), state: EnforcementState::NotEnforced(reason.into()) }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelperOutcome {
    pub exit: ExitState,
    pub duration_ms: u64,
    pub stdout: Captured,
    pub stderr: Captured,
    pub usage: Usage,
    pub enforcement: Vec<Enforcement>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RunResult {
    pub command: Vec<String>,
    pub backend: Backend,
    pub tier: Tier,
    pub exit: ExitState,
    pub duration_ms: u64,
    pub stdout: Captured,
    pub stderr: Captured,
    pub usage: Usage,
    pub cgroup: Option<CgroupUsage>,
    pub enforcement: Vec<Enforcement>,
    pub leftover_processes_killed: bool,
}

impl RunResult {
    pub fn succeeded(&self) -> bool {
        self.exit == ExitState::Exited { code: 0 }
    }
}
