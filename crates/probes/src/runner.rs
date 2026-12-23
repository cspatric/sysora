use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sysora_graph::Unavailable;
use sysora_telemetry::Timestamp;

use crate::fs::HostFs;
use crate::host;
use crate::process;
use crate::spec::{Meter, Probe, ProbeResult, ProbeSpec, ProbeState, Provenance};

pub(crate) fn clean(text: &str, max: usize) -> String {
    text.chars().map(|c| if c.is_control() { '?' } else { c }).take(max).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessRef {
    pub pid: u32,
    pub start: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CgroupRef(String);

impl CgroupRef {
    pub fn new(path: &str) -> Option<Self> {
        let trimmed = path.trim_start_matches('/');
        let sound = trimmed.len() <= 512
            && !trimmed.contains('\0')
            && trimmed.split('/').all(|part| part != ".." && part != ".");
        sound.then(|| Self(trimmed.to_owned()))
    }

    pub fn path(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Family {
    Cpu,
    Memory,
    Threads,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Top {
    pub family: Family,
    pub limit: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "probe", rename_all = "snake_case")]
pub enum Request {
    Status { target: ProcessRef },
    Io { target: ProcessRef },
    Limits { target: ProcessRef },
    FdSummary { target: ProcessRef },
    SmapsRollup { target: ProcessRef },
    Stack { target: ProcessRef },
    Mountinfo { target: ProcessRef },
    CgroupStats { cgroup: CgroupRef },
    SocketOwners { inode: u64 },
    TopEntities { top: Top },
    Filesystem { mount: String },
    LogTail { source: usize },
    HostPressure,
    HostMemory,
    HostLimits,
    DiskActivity,
}

impl Request {
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Status { .. } => "status",
            Self::Io { .. } => "io",
            Self::Limits { .. } => "limits",
            Self::FdSummary { .. } => "fd_summary",
            Self::SmapsRollup { .. } => "smaps_rollup",
            Self::Stack { .. } => "stack",
            Self::Mountinfo { .. } => "mountinfo",
            Self::CgroupStats { .. } => "cgroup_stats",
            Self::SocketOwners { .. } => "socket_owners",
            Self::TopEntities { .. } => "top_entities",
            Self::Filesystem { .. } => "filesystem",
            Self::LogTail { .. } => "log_tail",
            Self::HostPressure => "host_pressure",
            Self::HostMemory => "host_memory",
            Self::HostLimits => "host_limits",
            Self::DiskActivity => "disk_activity",
        }
    }

    pub fn spec(&self) -> ProbeSpec {
        match self {
            Self::Status { .. } => process::Status.spec(),
            Self::Io { .. } => process::Io.spec(),
            Self::Limits { .. } => process::Limits.spec(),
            Self::FdSummary { .. } => process::Fd.spec(),
            Self::SmapsRollup { .. } => process::Smaps.spec(),
            Self::Stack { .. } => process::Stack.spec(),
            Self::Mountinfo { .. } => process::Mountinfo.spec(),
            Self::CgroupStats { .. } => host::Cgroup.spec(),
            Self::SocketOwners { .. } => host::Owners.spec(),
            Self::TopEntities { .. } => host::TopEntities.spec(),
            Self::Filesystem { .. } => host::Filesystem.spec(),
            Self::LogTail { .. } => host::LogTail { sources: Vec::new() }.spec(),
            Self::HostPressure => host::Pressure.spec(),
            Self::HostMemory => host::Memory.spec(),
            Self::HostLimits => host::Limits.spec(),
            Self::DiskActivity => host::Disks.spec(),
        }
    }

    fn process(&self) -> Option<ProcessRef> {
        match self {
            Self::Status { target }
            | Self::Io { target }
            | Self::Limits { target }
            | Self::FdSummary { target }
            | Self::SmapsRollup { target }
            | Self::Stack { target }
            | Self::Mountinfo { target } => Some(*target),
            _ => None,
        }
    }

    fn entity(&self) -> Option<String> {
        match self {
            Self::CgroupStats { cgroup } => Some(format!("cgroup:{}", cgroup.path())),
            Self::SocketOwners { inode } => Some(format!("socket:{inode}")),
            Self::Filesystem { mount } => Some(format!("mount:{mount}")),
            Self::LogTail { source } => Some(format!("log:{source}")),
            other => {
                other.process().map(|target| format!("process:{}:{}", target.pid, target.start))
            }
        }
    }
}

#[derive(Debug)]
pub struct Runner {
    fs: HostFs,
    logs: Vec<PathBuf>,
}

impl Runner {
    pub fn new(fs: HostFs, logs: Vec<PathBuf>) -> Self {
        let logs = logs.into_iter().filter(|path| path.is_absolute()).take(16).collect();
        Self { fs, logs }
    }

    pub const fn fs(&self) -> &HostFs {
        &self.fs
    }

    pub fn log_sources(&self) -> usize {
        self.logs.len()
    }

    fn start_of(&self, pid: u32) -> Result<u64, Unavailable> {
        let text = self.fs.read_file(&self.fs.proc(&format!("{pid}/stat")), 4_096)?;
        host::start_time(&text.text).ok_or(Unavailable::Failed)
    }

    pub fn run(&self, request: &Request, at: Timestamp) -> ProbeResult {
        let spec = request.spec();
        let started = Meter::new(spec.time_budget);
        let result = |state, value: Value, sources: Vec<String>, notes: Vec<String>| {
            let output_bytes = value.to_string().len();
            ProbeResult {
                state,
                value,
                provenance: Provenance {
                    probe: spec.name.to_owned(),
                    sources,
                    at,
                    entity: request.entity(),
                },
                notes,
                elapsed_micros: u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX),
                output_bytes,
            }
        };
        if let Some(target) = request.process() {
            match self.start_of(target.pid) {
                Ok(start) if start == target.start => {}
                Ok(_) => {
                    return result(
                        ProbeState::Raced,
                        Value::Null,
                        Vec::new(),
                        vec!["the pid belongs to another process".to_owned()],
                    );
                }
                Err(why) => {
                    return result(
                        why.into(),
                        Value::Null,
                        vec![format!("/proc/{}/stat", target.pid)],
                        Vec::new(),
                    );
                }
            }
        }
        let (state, value, sources, mut notes) = self.dispatch(request, &started);
        let mut state = state;
        let mut value = value;
        if let Some(target) = request.process()
            && state != ProbeState::Raced
            && self.start_of(target.pid).ok() != Some(target.start)
        {
            return result(
                ProbeState::Raced,
                Value::Null,
                sources,
                vec!["the process ended while it was read".to_owned()],
            );
        }
        if value.to_string().len() > spec.max_output_bytes {
            value = Value::Null;
            state = ProbeState::Truncated;
            notes.push("the output exceeded its bound and was dropped".to_owned());
        }
        if started.expired() && state == ProbeState::Observed {
            state = ProbeState::Truncated;
            notes.push("the time budget ended".to_owned());
        }
        result(state, value, sources, notes)
    }

    fn dispatch(
        &self,
        request: &Request,
        meter: &Meter,
    ) -> (ProbeState, Value, Vec<String>, Vec<String>) {
        macro_rules! go {
            ($probe:expr, $input:expr) => {{
                let reading = $probe.read(&self.fs, $input, meter);
                let value =
                    reading.value.and_then(|v| serde_json::to_value(v).ok()).unwrap_or(Value::Null);
                (reading.state, value, reading.sources, reading.notes)
            }};
        }
        match request {
            Request::Status { target } => go!(process::Status, target),
            Request::Io { target } => go!(process::Io, target),
            Request::Limits { target } => go!(process::Limits, target),
            Request::FdSummary { target } => go!(process::Fd, target),
            Request::SmapsRollup { target } => go!(process::Smaps, target),
            Request::Stack { target } => go!(process::Stack, target),
            Request::Mountinfo { target } => go!(process::Mountinfo, target),
            Request::CgroupStats { cgroup } => go!(host::Cgroup, cgroup),
            Request::SocketOwners { inode } => go!(host::Owners, inode),
            Request::TopEntities { top } => go!(host::TopEntities, top),
            Request::Filesystem { mount } => {
                let sound =
                    mount.starts_with('/') && !mount.contains("..") && !mount.contains('\0');
                if sound {
                    go!(host::Filesystem, mount)
                } else {
                    (
                        ProbeState::Absent,
                        Value::Null,
                        Vec::new(),
                        vec!["the mount path is not acceptable".to_owned()],
                    )
                }
            }
            Request::LogTail { source } => {
                let probe = host::LogTail { sources: self.logs.clone() };
                go!(probe, source)
            }
            Request::HostPressure => go!(host::Pressure, &()),
            Request::HostMemory => go!(host::Memory, &()),
            Request::HostLimits => go!(host::Limits, &()),
            Request::DiskActivity => go!(host::Disks, &()),
        }
    }

    pub fn catalog() -> Vec<ProbeSpec> {
        let target = ProcessRef { pid: 0, start: 0 };
        let probes = [
            Request::Status { target },
            Request::Io { target },
            Request::Limits { target },
            Request::FdSummary { target },
            Request::SmapsRollup { target },
            Request::Stack { target },
            Request::Mountinfo { target },
            Request::CgroupStats { cgroup: CgroupRef(String::new()) },
            Request::SocketOwners { inode: 0 },
            Request::TopEntities { top: Top { family: Family::Cpu, limit: 1 } },
            Request::Filesystem { mount: "/".to_owned() },
            Request::LogTail { source: 0 },
            Request::HostPressure,
            Request::HostMemory,
            Request::HostLimits,
            Request::DiskActivity,
        ];
        probes.iter().map(Request::spec).collect()
    }
}
