#![allow(dead_code)]

use std::path::Path;
use std::time::Duration;

use serde_json::Value;
use sysora_agent::{
    ModelsStatus, PrivacyStatus, SinkStatus, StatusFile, StatusReport, StoreReport, TraceHeader,
    TraceWriter,
};
use sysora_cloud::Environment;
use sysora_observers::{Domain, Incident, Severity};
use sysora_redact::SamplingSnapshot;
use sysora_telemetry::{Labels, Metric, Sample, Timestamp, Unit};
use sysora_tool::{
    Call, CancelToken, Capability, Clock, Grant, ManualClock, Prepared, Provenance, Refusal,
    Registry, RiskClass, Scope, ToolError, ToolOutput,
};

pub const MEMORY: Metric = Metric::gauge("mem.used_percent", Unit::Percent);

pub fn at(seconds: u64) -> Timestamp {
    Timestamp::from_unix_millis(seconds * 1_000)
}

pub fn incident(id: &str, opened: u64, resolved: Option<u64>) -> Incident {
    Incident {
        id: id.to_owned(),
        domain: Domain::Memory,
        severity: Severity::Warning,
        peak_severity: Severity::Critical,
        opened_at: at(opened),
        updated_at: at(opened),
        resolved_at: resolved.map(at),
        members: Vec::new(),
    }
}

pub fn report(running: bool, updated: u64, incidents: Vec<Incident>) -> StatusReport {
    StatusReport {
        version: "0.1.0".to_owned(),
        running,
        pid: None,
        started_at: at(0),
        updated_at: at(updated),
        interval: Duration::from_secs(10),
        ticks: 7,
        environment: Environment::default(),
        last_tick: None,
        collectors: Vec::new(),
        capabilities: Vec::new(),
        observers: Vec::new(),
        models: ModelsStatus::Disabled,
        sinks: vec![SinkStatus { name: "stdout".to_owned(), failing: false, detail: None }],
        recorder: None,
        store: StoreReport::default(),
        incidents,
        governor: None,
        schedule: Vec::new(),
        flow: Vec::new(),
        stages: Vec::new(),
        caps: Vec::new(),
        stopped_reason: None,
        reload: None,
        history: None,
        calibration: None,
        privacy: PrivacyStatus::default(),
        sampling: SamplingSnapshot::default(),
    }
}

pub fn write_status(path: &Path, report: &StatusReport) {
    StatusFile::new(path).write(report).unwrap();
}

pub fn write_trace(path: &Path, rounds: &[Vec<(f64, Labels)>]) {
    let header = TraceHeader::new(
        "0.1.0",
        "boot-a",
        at(0),
        Duration::from_secs(10),
        [("host.name".to_owned(), "node-1".to_owned())].into(),
    );
    let mut writer = TraceWriter::create(path, 1 << 24, 2, header).unwrap();
    for (index, round) in rounds.iter().enumerate() {
        let when = at(10 * (index as u64 + 1));
        let samples: Vec<Sample> = round
            .iter()
            .map(|(value, labels)| Sample::new(&MEMORY, *value, when).labeled(labels.clone()))
            .collect();
        writer.append(when, &samples, &[]).unwrap();
    }
}

pub fn grant(capabilities: Vec<Capability>) -> Grant {
    Grant::new("grant-1", "tester", capabilities, RiskClass::Read).unwrap()
}

pub fn full_grant() -> Grant {
    grant(vec![
        Capability::any("status.read"),
        Capability::new("series.read", Scope::names(&["mem.used_percent"])),
    ])
}

pub fn registry(trace: Option<&Path>, status: &Path) -> Registry {
    let registry = Registry::new();
    sysora_evidence::register_all(&registry, trace.map(Path::to_path_buf), status.to_path_buf())
        .unwrap();
    registry
}

pub fn run(
    registry: &Registry,
    tool: &str,
    arguments: Value,
    grant: Grant,
) -> Result<ToolOutput, ToolError> {
    run_with(registry, tool, arguments, grant, &CancelToken::new())
}

pub fn run_with(
    registry: &Registry,
    tool: &str,
    arguments: Value,
    grant: Grant,
    cancel: &CancelToken,
) -> Result<ToolOutput, ToolError> {
    let clock = ManualClock::new(100_000);
    let call = Call::new("call-1", tool, arguments, "operator", grant)
        .with_provenance(Provenance::Operator);
    let prepared: Prepared = match registry.prepare(&call, clock.now()) {
        Ok(prepared) => prepared,
        Err(refusal) => return Err(ToolError::Denied(format!("{refusal:?}"))),
    };
    registry.execute(&prepared, cancel, &clock)
}

pub fn refusal(registry: &Registry, tool: &str, arguments: Value, grant: Grant) -> Refusal {
    let clock = ManualClock::new(100_000);
    let call = Call::new("call-1", tool, arguments, "operator", grant);
    registry.prepare(&call, clock.now()).unwrap_err()
}

pub fn labels(device: &str) -> Labels {
    Labels::single("device", device.to_owned())
}
