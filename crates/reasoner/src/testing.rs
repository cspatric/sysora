use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::Value;
use sysora_cognition::{
    CASE_SCHEMA, CaseFile, CaseScope, CpuClock, Evidence, Fact, Hypothesis, Mechanism, ProbeLog,
    Scope, StopReason, TABLE_VERSION, ThreadCpu,
};
use sysora_harness::ProbeRunner;
use sysora_probes::{CgroupRef, CostClass, ProbeState};
use sysora_telemetry::Timestamp;
use sysora_tool::{CancelToken, Capability, Execution, Handle, ManualClock, Tool, ToolError};

use crate::probes::{Ledger, LocalProbes, ProbeTool};
use crate::role::{CAPABILITY_PROBE, ProbeAllowance};
use crate::snapshot::{CgroupSnapshot, HostSnapshot, Materialized};

pub fn case() -> CaseFile {
    CaseFile {
        schema: CASE_SCHEMA,
        id: "incident-1".to_owned(),
        opened_at: Timestamp::from_unix_millis(5),
        trigger: "container".to_owned(),
        policy: "information_gain_per_cost".to_owned(),
        table_version: TABLE_VERSION,
        stop: Some(StopReason::Exhausted),
        leading: Mechanism::MemoryCgroupLimit,
        leading_belief: 0.62,
        hypotheses: vec![Hypothesis {
            mechanism: Mechanism::MemoryCgroupLimit,
            belief: 0.62,
            supporting: vec![Fact::CgroupMemoryNearLimit],
            contradicting: vec![Fact::HostMemoryLow],
            falsifying: vec![Fact::CgroupMemoryEvents],
        }],
        evidence: vec![
            Evidence {
                probe: "cgroup_stats".to_owned(),
                fact: Fact::CgroupMemoryNearLimit,
                holds: true,
            },
            Evidence { probe: "host_memory".to_owned(), fact: Fact::HostMemoryLow, holds: false },
        ],
        probes: vec![ProbeLog {
            probe: "cgroup_stats".to_owned(),
            state: ProbeState::Observed,
            cost: CostClass::C1,
            elapsed_micros: 90,
            output_bytes: 410,
            sources: vec!["/proc/pressure/memory".to_owned()],
        }],
        cpu_micros: 1_200,
        wall_micros: 4_000,
        limitations: vec!["hypothesis likelihoods are hand-set".to_owned()],
        scope: CaseScope {
            cgroup: Some("system.slice/app.service".to_owned()),
            mounts: vec!["/data".to_owned()],
            process: None,
        },
    }
}

#[derive(Debug)]
pub struct StepClock(AtomicU64);

impl CpuClock for StepClock {
    fn now(&self) -> Duration {
        Duration::from_micros(self.0.fetch_add(400_000, Ordering::SeqCst))
    }
}

pub fn near_limit() -> HostSnapshot {
    HostSnapshot {
        cgroup_path: Some("system.slice/app.service".to_owned()),
        cgroup: CgroupSnapshot {
            memory_current: Some(960),
            memory_max: Some(1_000),
            memory_max_events: Some(7),
            oom_kills: Some(0),
            memory_pressure: Some(31.0),
            ..CgroupSnapshot::default()
        },
        memory_total_kib: Some(1_000_000),
        memory_available_kib: Some(600_000),
        used_basis_points: Some(4_000),
        inodes_used_basis_points: Some(1_000),
        ..HostSnapshot::default()
    }
}

pub fn probes_over(
    snapshot: &HostSnapshot,
    allowance: ProbeAllowance,
    step: bool,
) -> (Materialized, Arc<LocalProbes>) {
    let host = snapshot.materialize().unwrap();
    let scope = Scope {
        process: None,
        cgroup: CgroupRef::new("system.slice/app.service"),
        mounts: vec!["/data".to_owned()],
    };
    let clock: Box<dyn CpuClock + Send + Sync> =
        if step { Box::new(StepClock(AtomicU64::new(0))) } else { Box::new(ThreadCpu) };
    let local = LocalProbes::new(host.runner(), scope, allowance, clock, Arc::new(Ledger::new()));
    (host, Arc::new(local))
}

pub fn call(tool: &ProbeTool, arguments: &Value) -> Result<Value, ToolError> {
    let probe = arguments["probe"].as_str().unwrap_or_default().to_owned();
    let handle = Handle::granting(
        "call-1",
        vec![Capability::new(CAPABILITY_PROBE, sysora_tool::Scope::names(&[probe.as_str()]))],
        CancelToken::new(),
    );
    let clock = ManualClock::new(5);
    let execution = Execution { call: "call-1", arguments, handle: &handle, clock: &clock };
    let output = tool.execute(&execution)?;
    tool.descriptor().output.validate(&output.value).unwrap();
    Ok(output.value)
}

#[derive(Debug)]
pub struct DirectRunner(pub ProbeTool);

impl ProbeRunner for DirectRunner {
    fn run(&self, tool: &str, arguments: &Value) -> Result<Value, String> {
        assert_eq!(tool, crate::role::TOOL_PROBE_RUN);
        call(&self.0, arguments).map_err(|error| error.to_string())
    }
}
