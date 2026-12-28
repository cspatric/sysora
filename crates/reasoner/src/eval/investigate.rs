use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use sysora_cognition::{
    Blackboard, Budgets, Candidate, CaseFile, CpuClock, InformationGainPerCost, Investigation,
    Policy, Step,
};
use sysora_telemetry::Timestamp;

use super::replay::Replay;
use crate::snapshot::Materialized;

const PROBE_TICK: Duration = Duration::from_millis(1);
const CPU_TICK_MICROS: u64 = 100;
const MAX_STEPS: usize = 512;

#[derive(Debug, Default)]
pub struct VirtualCpu {
    micros: AtomicU64,
}

impl CpuClock for VirtualCpu {
    fn now(&self) -> Duration {
        Duration::from_micros(self.micros.fetch_add(CPU_TICK_MICROS, Ordering::Relaxed))
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CheapestFirst;

impl Policy for CheapestFirst {
    fn name(&self) -> &'static str {
        "cheapest_first"
    }

    fn choose(&mut self, _: &Blackboard, remaining: &[Candidate]) -> Option<usize> {
        remaining
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| a.cost().total_cmp(&b.cost()).then_with(|| a.name.cmp(b.name)))
            .map(|(index, _)| index)
    }
}

pub fn shipping() -> Box<dyn Policy> {
    Box::new(InformationGainPerCost)
}

pub fn investigate(
    host: &Materialized,
    policy: Box<dyn Policy>,
    replay: &Replay,
    id: &str,
    trigger: &str,
) -> CaseFile {
    let runner = host.runner();
    let clock = VirtualCpu::default();
    let name = policy.name();
    let at = Timestamp::from_unix_millis(u64::try_from(replay.at).unwrap_or(0));
    let mut investigation =
        Investigation::open(id, trigger, at, &replay.scope, policy, Budgets::default(), false);
    let mut wall = Duration::ZERO;
    for _ in 0..MAX_STEPS {
        match investigation.step(&runner, wall, &clock, at) {
            Step::Probed(_) => wall += PROBE_TICK,
            Step::Wait(delay) => wall += delay,
            Step::Done(_) => break,
        }
    }
    investigation.case_file(name, wall)
}

#[cfg(test)]
mod tests {
    use sysora_cognition::{Fact, Mechanism, Scope};
    use sysora_probes::CgroupRef;

    use super::{CheapestFirst, investigate, shipping};
    use crate::eval::replay::Replay;
    use crate::snapshot::{CgroupSnapshot, HostSnapshot};

    fn limit_replay() -> Replay {
        let snapshot = HostSnapshot {
            cgroup_path: Some("app/svc".to_owned()),
            cgroup: CgroupSnapshot {
                memory_current: Some(990_000_000),
                memory_max: Some(1_000_000_000),
                memory_max_events: Some(12),
                oom_kills: Some(1),
                memory_pressure: Some(40.0),
                ..CgroupSnapshot::default()
            },
            memory_total_kib: Some(8_000_000),
            memory_available_kib: Some(6_000_000),
            memory_pressure: Some(0.5),
            cpu_pressure: Some(0.0),
            io_pressure: Some(0.0),
            runnable: Some(1),
            cpus: Some(4),
            ..HostSnapshot::default()
        };
        Replay {
            snapshot,
            scope: Scope { process: None, cgroup: CgroupRef::new("app/svc"), mounts: Vec::new() },
            at: 1_000,
        }
    }

    #[test]
    fn the_shipping_policy_finds_a_group_at_its_memory_limit() {
        let replay = limit_replay();
        let host = replay.snapshot.materialize().unwrap();
        let case = investigate(&host, shipping(), &replay, "run-1", "test");
        assert_eq!(case.leading, Mechanism::MemoryCgroupLimit);
        assert_eq!(case.policy, "information_gain_per_cost");
        assert!(
            case.evidence.iter().any(|item| item.fact == Fact::CgroupMemoryNearLimit && item.holds)
        );
        assert_eq!(case.scope.cgroup.as_deref(), Some("app/svc"));
    }

    #[test]
    fn the_cheapest_first_policy_runs_the_cheap_probes_first_and_is_deterministic() {
        let replay = limit_replay();
        let host = replay.snapshot.materialize().unwrap();
        let first = investigate(&host, Box::new(CheapestFirst), &replay, "run-1", "test");
        let again = investigate(&host, Box::new(CheapestFirst), &replay, "run-1", "test");
        let order = |case: &sysora_cognition::CaseFile| -> Vec<(String, f64)> {
            case.probes.iter().map(|probe| (probe.probe.clone(), probe.cost.weight())).collect()
        };
        assert_eq!(order(&first), order(&again));
        assert_eq!(first.evidence, again.evidence);
        assert_eq!(first.hypotheses, again.hypotheses);
        assert_eq!(first.leading, again.leading);
        assert_eq!(first.policy, "cheapest_first");
        let costs: Vec<f64> = first.probes.iter().map(|probe| probe.cost.weight()).collect();
        assert_ne!(costs.len(), 0);
        assert!(costs.first() <= costs.last());
    }

    #[test]
    fn an_empty_host_gives_an_undetermined_case_not_a_guess() {
        let replay = Replay { snapshot: HostSnapshot::default(), scope: Scope::default(), at: 5 };
        let host = replay.snapshot.materialize().unwrap();
        let case = investigate(&host, shipping(), &replay, "run-2", "test");
        assert_eq!(case.leading, Mechanism::Undetermined);
        assert!(case.evidence.iter().all(|item| !item.holds));
    }
}
