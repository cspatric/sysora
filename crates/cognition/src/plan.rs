use sysora_graph::Attribute;
use sysora_graph::{EntityKey, Graph, ProcessKey};
use sysora_probes::{CgroupRef, ProcessRef, Request, RiskClass, Runner};

use crate::mechanism::Fact;

#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub name: &'static str,
    pub requests: Vec<Request>,
    pub facts: Vec<Fact>,
}

impl Candidate {
    pub fn cost(&self) -> f64 {
        self.requests.iter().map(|r| r.spec().cost.weight()).sum()
    }

    pub fn sensitive(&self) -> bool {
        self.requests.iter().any(|r| r.spec().risk == RiskClass::ReadOnlySensitive)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scope {
    pub process: Option<ProcessRef>,
    pub cgroup: Option<CgroupRef>,
    pub mounts: Vec<String>,
}

impl Scope {
    pub fn candidates(&self, allow_sensitive: bool) -> Vec<Candidate> {
        let mut list = vec![
            Candidate {
                name: "host_pressure",
                requests: vec![Request::HostPressure],
                facts: vec![Fact::HostCpuPressure, Fact::HostMemoryPressure, Fact::HostIoPressure],
            },
            Candidate {
                name: "host_memory",
                requests: vec![Request::HostMemory],
                facts: vec![Fact::HostMemoryLow],
            },
            Candidate {
                name: "host_limits",
                requests: vec![Request::HostLimits],
                facts: vec![
                    Fact::RunQueueHigh,
                    Fact::HostFileHandlesNearLimit,
                    Fact::ConntrackNearLimit,
                ],
            },
        ];
        if let Some(cgroup) = &self.cgroup {
            list.push(Candidate {
                name: "cgroup_stats",
                requests: vec![Request::CgroupStats { cgroup: cgroup.clone() }],
                facts: vec![
                    Fact::CgroupMemoryNearLimit,
                    Fact::CgroupMemoryEvents,
                    Fact::CgroupMemoryPressure,
                    Fact::CgroupThrottled,
                    Fact::CgroupCpuPressure,
                    Fact::CgroupIoPressure,
                    Fact::PidsNearLimit,
                ],
            });
        }
        list.push(Candidate {
            name: "disk_activity",
            requests: vec![Request::DiskActivity],
            facts: vec![Fact::DeviceBusy],
        });
        for mount in &self.mounts {
            list.push(Candidate {
                name: "filesystem",
                requests: vec![Request::Filesystem { mount: mount.clone() }],
                facts: vec![Fact::FilesystemFull, Fact::InodesFull],
            });
        }
        if let Some(target) = self.process {
            list.push(Candidate {
                name: "fd_summary",
                requests: vec![Request::FdSummary { target }, Request::Limits { target }],
                facts: vec![Fact::ProcessFdNearLimit],
            });
        }
        list.retain(|candidate| allow_sensitive || !candidate.sensitive());
        list
    }
}

#[derive(Debug)]
pub struct Cartographer;

impl Cartographer {
    pub fn scope(graph: &Graph, process: ProcessKey, mounts: Vec<String>) -> Scope {
        let target = ProcessRef { pid: process.pid, start: process.started };
        let cgroup = graph
            .find(&EntityKey::Process(process))
            .and_then(|entity| graph.cgroup_of(entity.id))
            .and_then(|id| graph.get(id))
            .and_then(|entity| entity.attributes.get(Attribute::Path))
            .and_then(CgroupRef::new);
        Scope { process: Some(target), cgroup, mounts }
    }

    pub fn can_run(runner: &Runner) -> bool {
        runner.fs().paths().proc().exists()
    }
}
