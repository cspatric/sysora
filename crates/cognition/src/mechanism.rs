use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mechanism {
    MemoryCgroupLimit,
    MemoryGlobalReclaim,
    CpuRunQueueSaturation,
    CpuThrottling,
    IoDeviceSaturation,
    IoCgroupThrottling,
    FdExhaustion,
    PidExhaustion,
    DiskSpaceExhaustion,
    InodeExhaustion,
    ConntrackExhaustion,
    Undetermined,
}

impl Mechanism {
    pub const ALL: [Self; 12] = [
        Self::MemoryCgroupLimit,
        Self::MemoryGlobalReclaim,
        Self::CpuRunQueueSaturation,
        Self::CpuThrottling,
        Self::IoDeviceSaturation,
        Self::IoCgroupThrottling,
        Self::FdExhaustion,
        Self::PidExhaustion,
        Self::DiskSpaceExhaustion,
        Self::InodeExhaustion,
        Self::ConntrackExhaustion,
        Self::Undetermined,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MemoryCgroupLimit => "memory_cgroup_limit",
            Self::MemoryGlobalReclaim => "memory_global_reclaim",
            Self::CpuRunQueueSaturation => "cpu_run_queue_saturation",
            Self::CpuThrottling => "cpu_throttling",
            Self::IoDeviceSaturation => "io_device_saturation",
            Self::IoCgroupThrottling => "io_cgroup_throttling",
            Self::FdExhaustion => "fd_exhaustion",
            Self::PidExhaustion => "pid_exhaustion",
            Self::DiskSpaceExhaustion => "disk_space_exhaustion",
            Self::InodeExhaustion => "inode_exhaustion",
            Self::ConntrackExhaustion => "conntrack_exhaustion",
            Self::Undetermined => "undetermined",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::MemoryCgroupLimit => {
                "a control group is at its memory limit and reclaims or kills inside it"
            }
            Self::MemoryGlobalReclaim => "the host is short of memory and reclaims for every task",
            Self::CpuRunQueueSaturation => "more tasks are runnable than there are CPUs",
            Self::CpuThrottling => "a control group uses its CPU quota and is throttled",
            Self::IoDeviceSaturation => {
                "a block device is saturated and every task that uses it waits"
            }
            Self::IoCgroupThrottling => {
                "a control group waits for storage while the device has room"
            }
            Self::FdExhaustion => "a process is close to its limit of open descriptors",
            Self::PidExhaustion => "a control group is close to its limit of tasks",
            Self::DiskSpaceExhaustion => "a filesystem has no free blocks",
            Self::InodeExhaustion => "a filesystem has no free inodes",
            Self::ConntrackExhaustion => "the connection tracking table is nearly full",
            Self::Undetermined => "the evidence supports no listed mechanism",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fact {
    CgroupMemoryNearLimit,
    CgroupMemoryEvents,
    CgroupMemoryPressure,
    HostMemoryLow,
    HostMemoryPressure,
    RunQueueHigh,
    HostCpuPressure,
    CgroupThrottled,
    CgroupCpuPressure,
    DeviceBusy,
    HostIoPressure,
    CgroupIoPressure,
    ProcessFdNearLimit,
    HostFileHandlesNearLimit,
    PidsNearLimit,
    FilesystemFull,
    InodesFull,
    ConntrackNearLimit,
}

impl Fact {
    pub const ALL: [Self; 18] = [
        Self::CgroupMemoryNearLimit,
        Self::CgroupMemoryEvents,
        Self::CgroupMemoryPressure,
        Self::HostMemoryLow,
        Self::HostMemoryPressure,
        Self::RunQueueHigh,
        Self::HostCpuPressure,
        Self::CgroupThrottled,
        Self::CgroupCpuPressure,
        Self::DeviceBusy,
        Self::HostIoPressure,
        Self::CgroupIoPressure,
        Self::ProcessFdNearLimit,
        Self::HostFileHandlesNearLimit,
        Self::PidsNearLimit,
        Self::FilesystemFull,
        Self::InodesFull,
        Self::ConntrackNearLimit,
    ];
}

pub const TABLE_VERSION: u32 = 1;
const UNRELATED: f64 = 0.08;
const UNDETERMINED: f64 = 0.04;

type Row = &'static [(Fact, f64)];

const fn row(mechanism: Mechanism) -> Row {
    use Fact::{
        CgroupCpuPressure, CgroupIoPressure, CgroupMemoryEvents, CgroupMemoryNearLimit,
        CgroupMemoryPressure, CgroupThrottled, ConntrackNearLimit, DeviceBusy, FilesystemFull,
        HostCpuPressure, HostFileHandlesNearLimit, HostIoPressure, HostMemoryLow,
        HostMemoryPressure, InodesFull, PidsNearLimit, ProcessFdNearLimit, RunQueueHigh,
    };
    match mechanism {
        Mechanism::MemoryCgroupLimit => &[
            (CgroupMemoryNearLimit, 0.9),
            (CgroupMemoryEvents, 0.8),
            (CgroupMemoryPressure, 0.8),
            (HostMemoryLow, 0.15),
            (HostMemoryPressure, 0.2),
        ],
        Mechanism::MemoryGlobalReclaim => {
            &[(HostMemoryLow, 0.9), (HostMemoryPressure, 0.85), (CgroupMemoryPressure, 0.5)]
        }
        Mechanism::CpuRunQueueSaturation => {
            &[(RunQueueHigh, 0.9), (HostCpuPressure, 0.85), (CgroupCpuPressure, 0.5)]
        }
        Mechanism::CpuThrottling => {
            &[(CgroupThrottled, 0.9), (CgroupCpuPressure, 0.8), (HostCpuPressure, 0.15)]
        }
        Mechanism::IoDeviceSaturation => {
            &[(DeviceBusy, 0.85), (HostIoPressure, 0.85), (CgroupIoPressure, 0.5)]
        }
        Mechanism::IoCgroupThrottling => {
            &[(CgroupIoPressure, 0.9), (HostIoPressure, 0.3), (DeviceBusy, 0.1)]
        }
        Mechanism::FdExhaustion => &[(ProcessFdNearLimit, 0.9), (HostFileHandlesNearLimit, 0.3)],
        Mechanism::PidExhaustion => &[(PidsNearLimit, 0.9)],
        Mechanism::DiskSpaceExhaustion => &[(FilesystemFull, 0.95)],
        Mechanism::InodeExhaustion => &[(InodesFull, 0.95)],
        Mechanism::ConntrackExhaustion => &[(ConntrackNearLimit, 0.95)],
        Mechanism::Undetermined => &[],
    }
}

pub fn likelihood(mechanism: Mechanism, fact: Fact) -> f64 {
    let base = if mechanism == Mechanism::Undetermined { UNDETERMINED } else { UNRELATED };
    row(mechanism).iter().find(|(f, _)| *f == fact).map_or(base, |(_, p)| *p)
}

#[cfg(test)]
pub fn vocabulary() -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for mechanism in Mechanism::ALL {
        words.push(mechanism.as_str().to_owned());
        words.push(mechanism.description().to_owned());
    }
    for fact in Fact::ALL {
        words.push(format!("{fact:?}"));
    }
    words
}

#[cfg(test)]
mod tests {
    use super::{Fact, Mechanism, likelihood, vocabulary};

    #[test]
    fn every_probability_is_strictly_inside_zero_and_one() {
        for mechanism in Mechanism::ALL {
            for fact in Fact::ALL {
                let p = likelihood(mechanism, fact);
                assert!(p > 0.0 && p < 1.0, "{mechanism:?} {fact:?} {p}");
            }
        }
    }

    #[test]
    fn no_hypothesis_or_fact_names_an_application_framework_or_product() {
        let banned = [
            "postgres",
            "mysql",
            "maria",
            "nginx",
            "apache",
            "redis",
            "kafka",
            "mongo",
            "rabbit",
            "elastic",
            "docker",
            "kubernetes",
            "k8s",
            "java",
            "jvm",
            "python",
            "django",
            "rails",
            "node",
            "spring",
            "tomcat",
            "systemd",
            "prometheus",
            "grafana",
            "etcd",
            "haproxy",
            "memcached",
            "cassandra",
            "oracle",
            "sqlserver",
            "envoy",
            "istio",
        ];
        for text in vocabulary() {
            let lower = text.to_lowercase();
            for word in lower.split(|c: char| !c.is_ascii_alphanumeric()) {
                assert!(!banned.contains(&word), "{text} contains {word}");
            }
        }
    }
}
