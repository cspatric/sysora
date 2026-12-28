use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysora_probes::{ProbeState, Request, Runner};
use sysora_telemetry::Timestamp;

use crate::belief::Blackboard;
use crate::budget::{Budgets, CpuClock};
use crate::casefile::{CASE_SCHEMA, CaseFile, CaseScope, MAX_LOGGED_PROBES, ProbeLog};
use crate::facts::{facts_from, fd_fact};
use crate::mechanism::TABLE_VERSION;
use crate::plan::{Candidate, Scope};
use crate::policy::Policy;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    Confident,
    Exhausted,
    NoInformation,
    CpuBudget,
    WallBudget,
    ProbeBudget,
}

impl StopReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Confident => "confident",
            Self::Exhausted => "exhausted",
            Self::NoInformation => "no_information",
            Self::CpuBudget => "cpu_budget",
            Self::WallBudget => "wall_budget",
            Self::ProbeBudget => "probe_budget",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Info,
    Warning,
    Critical,
}

#[derive(Clone, Copy, Debug)]
pub struct Sentinel {
    pub min_severity: Severity,
    pub max_concurrent: usize,
}

impl Sentinel {
    pub fn admits(&self, active: usize, severity: Severity) -> bool {
        active < self.max_concurrent && severity >= self.min_severity
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Probed(&'static str),
    Wait(Duration),
    Done(StopReason),
}

pub struct Investigation {
    id: String,
    trigger: String,
    opened_at: Timestamp,
    board: Blackboard,
    remaining: Vec<Candidate>,
    policy: Box<dyn Policy>,
    budgets: Budgets,
    wall_start: Option<Duration>,
    cpu_spent: Duration,
    probes: Vec<ProbeLog>,
    calls: usize,
    stopped: Option<StopReason>,
    scope: CaseScope,
}

impl std::fmt::Debug for Investigation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Investigation")
            .field("id", &self.id)
            .field("calls", &self.calls)
            .field("stopped", &self.stopped)
            .finish_non_exhaustive()
    }
}

impl Investigation {
    pub fn open(
        id: &str,
        trigger: &str,
        opened_at: Timestamp,
        scope: &Scope,
        policy: Box<dyn Policy>,
        budgets: Budgets,
        allow_sensitive: bool,
    ) -> Self {
        Self {
            id: id.to_owned(),
            trigger: trigger.to_owned(),
            opened_at,
            board: Blackboard::new(),
            remaining: scope.candidates(allow_sensitive),
            policy,
            budgets,
            wall_start: None,
            cpu_spent: Duration::ZERO,
            probes: Vec::new(),
            calls: 0,
            stopped: None,
            scope: CaseScope::from(scope),
        }
    }

    pub const fn stopped(&self) -> Option<StopReason> {
        self.stopped
    }

    pub const fn calls(&self) -> usize {
        self.calls
    }

    pub const fn cpu_spent(&self) -> Duration {
        self.cpu_spent
    }

    pub fn board(&self) -> &Blackboard {
        &self.board
    }

    pub fn probe_log(&self) -> &[ProbeLog] {
        &self.probes
    }

    fn stop(&mut self, reason: StopReason) -> Step {
        self.stopped = Some(reason);
        Step::Done(reason)
    }

    pub fn step(
        &mut self,
        runner: &Runner,
        wall: Duration,
        cpu: &dyn CpuClock,
        at: Timestamp,
    ) -> Step {
        if let Some(reason) = self.stopped {
            return Step::Done(reason);
        }
        let started = *self.wall_start.get_or_insert(wall);
        let elapsed = wall.saturating_sub(started);
        if self.board.confident() && self.policy.stops_when_confident() {
            return self.stop(StopReason::Confident);
        }
        if self.remaining.is_empty() {
            return self.stop(StopReason::Exhausted);
        }
        if elapsed >= self.budgets.wall {
            return self.stop(StopReason::WallBudget);
        }
        if self.cpu_spent >= self.budgets.cpu {
            return self.stop(StopReason::CpuBudget);
        }
        if self.calls >= self.budgets.max_probes {
            return self.stop(StopReason::ProbeBudget);
        }
        let due = self.cpu_spent.as_secs_f64() / self.budgets.core_share;
        if elapsed.as_secs_f64() < due {
            let delay = Duration::from_secs_f64(due - elapsed.as_secs_f64());
            return Step::Wait(delay.max(Duration::from_millis(1)));
        }
        let Some(index) = self.policy.choose(&self.board, &self.remaining) else {
            return self.stop(StopReason::NoInformation);
        };
        let candidate = self.remaining.remove(index);
        self.run(&candidate, runner, cpu, at);
        Step::Probed(candidate.name)
    }

    fn run(&mut self, candidate: &Candidate, runner: &Runner, cpu: &dyn CpuClock, at: Timestamp) {
        let mut results = Vec::new();
        for request in &candidate.requests {
            let before = cpu.now();
            let result = runner.run(request, at);
            self.cpu_spent += cpu.now().saturating_sub(before);
            self.calls += 1;
            if self.probes.len() < MAX_LOGGED_PROBES {
                self.probes.push(ProbeLog {
                    probe: request.name().to_owned(),
                    state: result.state,
                    cost: request.spec().cost,
                    elapsed_micros: result.elapsed_micros,
                    output_bytes: result.output_bytes,
                    sources: result.provenance.sources.clone(),
                });
            }
            results.push((request.clone(), result));
        }
        let mut facts = Vec::new();
        if candidate.name == "fd_summary" {
            let summary = results.iter().find(|(r, _)| matches!(r, Request::FdSummary { .. }));
            let limits = results.iter().find(|(r, _)| matches!(r, Request::Limits { .. }));
            facts.extend(summary.zip(limits).and_then(|(s, l)| fd_fact(&s.1, &l.1)));
        } else {
            for (request, result) in &results {
                facts.extend(facts_from(request, result));
            }
        }
        for (fact, holds) in facts {
            self.board.record(candidate.name, fact, holds);
        }
    }

    pub fn case_file(&self, policy_name: &str, wall: Duration) -> CaseFile {
        let (leading, leading_belief) = self.board.leading();
        let mut limitations = vec![
            "hypothesis likelihoods are hand-set and have not been calibrated on real hosts"
                .to_owned(),
            "counters are read once, so a past event and a current one look alike".to_owned(),
        ];
        let blocked = self
            .probes
            .iter()
            .filter(|p| {
                matches!(p.state, ProbeState::Denied | ProbeState::Absent | ProbeState::Raced)
            })
            .count();
        if blocked > 0 {
            limitations.push(format!("{blocked} probe calls returned no value"));
        }
        CaseFile {
            schema: CASE_SCHEMA,
            id: self.id.clone(),
            opened_at: self.opened_at,
            trigger: self.trigger.clone(),
            policy: policy_name.to_owned(),
            table_version: TABLE_VERSION,
            stop: self.stopped,
            leading,
            leading_belief,
            hypotheses: self.board.hypotheses().into_iter().take(6).collect(),
            evidence: self.board.evidence().to_vec(),
            probes: self.probes.clone(),
            cpu_micros: u64::try_from(self.cpu_spent.as_micros()).unwrap_or(u64::MAX),
            wall_micros: u64::try_from(
                wall.saturating_sub(self.wall_start.unwrap_or(wall)).as_micros(),
            )
            .unwrap_or(u64::MAX),
            limitations,
            scope: self.scope.clone(),
        }
    }
}
