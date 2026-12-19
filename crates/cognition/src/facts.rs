use serde_json::Value;
use sysora_probes::{ProbeResult, ProbeState, Request};

use crate::mechanism::Fact;

const PRESSURE: f64 = 10.0;
const NEAR: f64 = 0.9;
const LOW_MEMORY: f64 = 0.08;
const FULL_PERCENT: f64 = 95.0;
const BUSY_IN_FLIGHT: u64 = 8;
const THROTTLED: f64 = 0.2;

fn number(value: &Value) -> Option<f64> {
    value.as_f64()
}

fn ratio(numerator: &Value, denominator: &Value) -> Option<f64> {
    let (n, d) = (number(numerator)?, number(denominator)?);
    (d > 0.0).then_some(n / d)
}

fn stall(value: &Value) -> Option<bool> {
    number(&value["some_avg10"]).map(|v| v >= PRESSURE)
}

fn usable(result: &ProbeResult) -> bool {
    matches!(result.state, ProbeState::Observed | ProbeState::Truncated) && !result.value.is_null()
}

fn cgroup(value: &Value, out: &mut Vec<(Fact, bool)>) {
    out.push((
        Fact::CgroupMemoryNearLimit,
        ratio(&value["memory_current"], &value["memory_max"]).is_some_and(|r| r >= NEAR),
    ));
    let events = ["memory_max_events", "memory_oom_kills"]
        .iter()
        .any(|key| number(&value[*key]).is_some_and(|v| v > 0.0));
    out.push((Fact::CgroupMemoryEvents, events));
    out.extend([
        (Fact::CgroupMemoryPressure, stall(&value["memory_pressure"]).unwrap_or(false)),
        (Fact::CgroupCpuPressure, stall(&value["cpu_pressure"]).unwrap_or(false)),
        (Fact::CgroupIoPressure, stall(&value["io_pressure"]).unwrap_or(false)),
        (
            Fact::CgroupThrottled,
            ratio(&value["cpu_throttled_periods"], &value["cpu_periods"])
                .is_some_and(|r| r >= THROTTLED),
        ),
        (
            Fact::PidsNearLimit,
            ratio(&value["pids_current"], &value["pids_max"]).is_some_and(|r| r >= NEAR),
        ),
    ]);
}

fn host_limits(value: &Value, out: &mut Vec<(Fact, bool)>) {
    let cpus = number(&value["cpus"]);
    let runnable = number(&value["runnable"]);
    if let Some((cpus, runnable)) = cpus.zip(runnable) {
        out.push((Fact::RunQueueHigh, runnable > 2.0 * cpus));
    }
    if let Some(r) = ratio(&value["file_handles_used"], &value["file_handles_max"]) {
        out.push((Fact::HostFileHandlesNearLimit, r >= NEAR));
    }
    if let Some(r) = ratio(&value["conntrack_count"], &value["conntrack_max"]) {
        out.push((Fact::ConntrackNearLimit, r >= NEAR));
    }
}

pub fn facts_from(request: &Request, result: &ProbeResult) -> Vec<(Fact, bool)> {
    let mut out = Vec::new();
    if !usable(result) {
        return out;
    }
    let value = &result.value;
    match request {
        Request::CgroupStats { .. } => cgroup(value, &mut out),
        Request::HostPressure => {
            for (fact, key) in [
                (Fact::HostCpuPressure, "cpu"),
                (Fact::HostMemoryPressure, "memory"),
                (Fact::HostIoPressure, "io"),
            ] {
                if let Some(holds) = stall(&value[key]) {
                    out.push((fact, holds));
                }
            }
        }
        Request::HostMemory => {
            if let Some(r) = ratio(&value["available_bytes"], &value["total_bytes"]) {
                out.push((Fact::HostMemoryLow, r <= LOW_MEMORY));
            }
        }
        Request::HostLimits => host_limits(value, &mut out),
        Request::DiskActivity => {
            let busy = value["devices"].as_array().is_some_and(|devices| {
                devices.iter().any(|d| d["in_flight"].as_u64().is_some_and(|n| n >= BUSY_IN_FLIGHT))
            });
            out.push((Fact::DeviceBusy, busy));
        }
        Request::Filesystem { .. } => {
            if let Some(used) = number(&value["used_percent"]) {
                out.push((Fact::FilesystemFull, used >= FULL_PERCENT));
            }
            if let Some(used) = number(&value["inodes_used_percent"]) {
                out.push((Fact::InodesFull, used >= FULL_PERCENT));
            }
        }
        _ => {}
    }
    out
}

pub fn fd_fact(summary: &ProbeResult, limits: &ProbeResult) -> Option<(Fact, bool)> {
    if !usable(summary) || !usable(limits) {
        return None;
    }
    let soft = limits.value["open_files_soft"]["value"].as_f64()?;
    let total = number(&summary.value["total"])?;
    Some((Fact::ProcessFdNearLimit, soft > 0.0 && total / soft >= NEAR))
}
