use serde::Deserialize;

use super::DefinitionError;
use crate::util::valid_identifier;

pub const DOMAINS: [&str; 7] =
    ["cpu", "memory", "storage", "network", "kernel", "container", "agent"];

pub const MECHANISMS: [&str; 19] = [
    "cpu_saturation",
    "cpu_throttling",
    "memory_growth",
    "memory_pressure",
    "memory_thrashing",
    "oom_kill",
    "disk_fill",
    "inode_exhaustion",
    "io_saturation",
    "io_limit",
    "read_only_remount",
    "hung_mount",
    "network_delay",
    "network_loss",
    "network_bandwidth_cap",
    "descriptor_exhaustion",
    "process_exhaustion",
    "noisy_neighbor",
    "dependency_failure",
];

pub const MAXIMUM_TOLERANCE_SECONDS: u32 = 900;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tolerance {
    pub before_seconds: u32,
    pub after_seconds: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GrowthPattern {
    Linear,
    Sawtooth,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FillPattern {
    Linear,
    Bursty,
    Rotating,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NetworkEffect {
    Delay { milliseconds: u32 },
    Loss { percent: f64 },
    Bandwidth { kilobits_per_second: u32 },
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Injection {
    CpuBurn { threads_per_cpu: u32, nice: i32, quota_percent: Option<u32> },
    MemoryGrowth { pattern: GrowthPattern, percent_of_total: u32, period_seconds: u32 },
    MemoryPressure { limit_mib: u32, working_set_mib: u32 },
    MemoryThrash { limit_mib: u32, file_mib: u32 },
    OomKill { limit_mib: u32, allocate_mib: u32 },
    DiskFill { pattern: FillPattern, size_mib: u32 },
    InodeExhaustion { size_mib: u32, inodes: u32 },
    IoSaturation { read_mib: u32, readers: u32, write_cap_mib: u32 },
    IoLimit { read_mib: u32, bytes_per_second: u64 },
    ReadOnlyRemount { size_mib: u32 },
    NetworkDelay { milliseconds: u32 },
    NetworkLoss { percent: f64 },
    NetworkBandwidth { kilobits_per_second: u32 },
    DescriptorExhaustion { limit: u32 },
    ProcessExhaustion { tasks_max: u32 },
    NoisyNeighbor { victim_threads: u32, hog_threads: u32 },
    DependencyFailure {},
    HungMount {},
}

impl Injection {
    pub fn network_effect(&self) -> Option<NetworkEffect> {
        match *self {
            Self::NetworkDelay { milliseconds } => Some(NetworkEffect::Delay { milliseconds }),
            Self::NetworkLoss { percent } => Some(NetworkEffect::Loss { percent }),
            Self::NetworkBandwidth { kilobits_per_second } => {
                Some(NetworkEffect::Bandwidth { kilobits_per_second })
            }
            _ => None,
        }
    }

    pub fn allowed_mechanisms(&self) -> &'static [&'static str] {
        match self {
            Self::CpuBurn { quota_percent: None, .. } => &["cpu_saturation"],
            Self::CpuBurn { .. } => &["cpu_throttling"],
            Self::MemoryGrowth { .. } => &["memory_growth"],
            Self::MemoryPressure { .. } => &["memory_pressure"],
            Self::MemoryThrash { .. } => &["memory_thrashing"],
            Self::OomKill { .. } => &["oom_kill"],
            Self::DiskFill { .. } => &["disk_fill"],
            Self::InodeExhaustion { .. } => &["inode_exhaustion"],
            Self::IoSaturation { .. } => &["io_saturation"],
            Self::IoLimit { .. } => &["io_limit"],
            Self::ReadOnlyRemount { .. } => &["read_only_remount"],
            Self::NetworkDelay { .. } => &["network_delay"],
            Self::NetworkLoss { .. } => &["network_loss"],
            Self::NetworkBandwidth { .. } => &["network_bandwidth_cap"],
            Self::DescriptorExhaustion { .. } => &["descriptor_exhaustion"],
            Self::ProcessExhaustion { .. } => &["process_exhaustion"],
            Self::NoisyNeighbor { .. } => &["noisy_neighbor"],
            Self::DependencyFailure {} => &["dependency_failure"],
            Self::HungMount {} => &["hung_mount"],
        }
    }

    fn validate(&self, id: &str) -> Result<(), DefinitionError> {
        let bad = |what: &str| DefinitionError::invalid(id, what);
        match *self {
            Self::CpuBurn { threads_per_cpu, nice, quota_percent } => {
                within(id, "threads_per_cpu", threads_per_cpu, 1, 4)?;
                if !(0..=19).contains(&nice) {
                    return Err(bad("nice must be from 0 to 19"));
                }
                if let Some(quota) = quota_percent {
                    within(id, "quota_percent", quota, 1, 800)?;
                }
            }
            Self::MemoryGrowth { percent_of_total, period_seconds, .. } => {
                within(id, "percent_of_total", percent_of_total, 1, 40)?;
                within(id, "period_seconds", period_seconds, 5, 3600)?;
            }
            Self::MemoryPressure { limit_mib, working_set_mib } => {
                within(id, "limit_mib", limit_mib, 32, 4096)?;
                within(id, "working_set_mib", working_set_mib, limit_mib, 8192)?;
            }
            Self::MemoryThrash { limit_mib, file_mib } => {
                within(id, "limit_mib", limit_mib, 32, 4096)?;
                within(id, "file_mib", file_mib, limit_mib, 8192)?;
            }
            Self::OomKill { limit_mib, allocate_mib } => {
                within(id, "limit_mib", limit_mib, 16, 2048)?;
                within(id, "allocate_mib", allocate_mib, limit_mib + 1, 4096)?;
            }
            Self::DiskFill { size_mib, .. } | Self::ReadOnlyRemount { size_mib } => {
                within(id, "size_mib", size_mib, 4, 2048)?;
            }
            Self::InodeExhaustion { size_mib, inodes } => {
                within(id, "size_mib", size_mib, 4, 2048)?;
                within(id, "inodes", inodes, 64, 1_000_000)?;
            }
            Self::IoSaturation { read_mib, readers, write_cap_mib } => {
                within(id, "read_mib", read_mib, 16, 4096)?;
                within(id, "readers", readers, 1, 16)?;
                within(id, "write_cap_mib", write_cap_mib, 0, 4096)?;
            }
            Self::IoLimit { read_mib, bytes_per_second } => {
                within(id, "read_mib", read_mib, 16, 4096)?;
                if !(65_536..=1_073_741_824).contains(&bytes_per_second) {
                    return Err(bad("bytes_per_second must be from 65536 to 1073741824"));
                }
            }
            Self::NetworkDelay { milliseconds } => {
                within(id, "milliseconds", milliseconds, 1, 5000)?;
            }
            Self::NetworkLoss { percent } => {
                if !(0.1..=50.0).contains(&percent) {
                    return Err(bad("percent must be from 0.1 to 50"));
                }
            }
            Self::NetworkBandwidth { kilobits_per_second } => {
                within(id, "kilobits_per_second", kilobits_per_second, 8, 1_000_000)?;
            }
            Self::DescriptorExhaustion { limit } => {
                within(id, "limit", limit, 64, 1_000_000)?;
            }
            Self::ProcessExhaustion { tasks_max } => {
                within(id, "tasks_max", tasks_max, 16, 4096)?;
            }
            Self::NoisyNeighbor { victim_threads, hog_threads } => {
                within(id, "victim_threads", victim_threads, 1, 8)?;
                within(id, "hog_threads", hog_threads, 1, 16)?;
            }
            Self::DependencyFailure {} | Self::HungMount {} => {}
        }
        Ok(())
    }
}

fn within(id: &str, name: &str, value: u32, low: u32, high: u32) -> Result<(), DefinitionError> {
    if (low..=high).contains(&value) {
        Ok(())
    } else {
        Err(DefinitionError::invalid(id, &format!("{name} must be from {low} to {high}")))
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FaultFile {
    pub schema: u32,
    pub id: String,
    pub description: String,
    pub mechanism: String,
    pub domains: Vec<String>,
    pub workloads: Vec<String>,
    pub tolerance: Tolerance,
    pub minimum_fault_seconds: u32,
    pub inject: Injection,
}

impl FaultFile {
    pub fn validate(&self) -> Result<(), DefinitionError> {
        let id = self.id.as_str();
        if !valid_identifier(id) {
            return Err(DefinitionError::invalid(id, "the id must be lower case kebab"));
        }
        if self.description.trim().is_empty() {
            return Err(DefinitionError::invalid(id, "the description is empty"));
        }
        if !MECHANISMS.contains(&self.mechanism.as_str()) {
            return Err(DefinitionError::invalid(id, "the mechanism class is not known"));
        }
        if !self.inject.allowed_mechanisms().contains(&self.mechanism.as_str()) {
            return Err(DefinitionError::invalid(
                id,
                "the mechanism class does not match the injection kind",
            ));
        }
        if self.domains.is_empty() {
            return Err(DefinitionError::invalid(id, "a fault needs at least one domain"));
        }
        if let Some(unknown) = self.domains.iter().find(|d| !DOMAINS.contains(&d.as_str())) {
            return Err(DefinitionError::invalid(id, &format!("unknown domain {unknown}")));
        }
        if self.workloads.is_empty() {
            return Err(DefinitionError::invalid(id, "a fault needs at least one workload"));
        }
        let tolerance = &self.tolerance;
        if tolerance.before_seconds > MAXIMUM_TOLERANCE_SECONDS
            || tolerance.after_seconds > MAXIMUM_TOLERANCE_SECONDS
        {
            return Err(DefinitionError::invalid(
                id,
                "a tolerance window is longer than 900 seconds",
            ));
        }
        within(id, "minimum_fault_seconds", self.minimum_fault_seconds, 5, 3600)?;
        self.inject.validate(id)
    }
}

#[cfg(test)]
mod tests {
    use super::{FaultFile, Injection};

    fn parse(text: &str) -> FaultFile {
        toml::from_str(text).unwrap()
    }

    const CPU: &str = r#"
schema = 1
id = "cpu-runaway"
description = "A CPU stressor in one cgroup"
mechanism = "cpu_saturation"
domains = ["cpu"]
workloads = ["cpu-generator"]
minimum_fault_seconds = 20
[tolerance]
before_seconds = 15
after_seconds = 120
[inject]
kind = "cpu-burn"
threads_per_cpu = 1
nice = 19
"#;

    #[test]
    fn a_complete_definition_parses_and_validates() {
        let fault = parse(CPU);
        assert_eq!(
            fault.inject,
            Injection::CpuBurn { threads_per_cpu: 1, nice: 19, quota_percent: None }
        );
        fault.validate().unwrap();
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let text = CPU.replace("nice = 19", "nice = 19\nextra = 1");
        assert!(toml::from_str::<FaultFile>(&text).is_err());
    }

    #[test]
    fn a_quota_turns_the_burn_into_throttling() {
        let text = CPU.replace("nice = 19", "nice = 19\nquota_percent = 25");
        let fault = parse(&text);
        assert!(fault.validate().is_err());
        let mut fixed = fault;
        fixed.mechanism = "cpu_throttling".to_owned();
        fixed.validate().unwrap();
    }

    #[test]
    fn out_of_range_parameters_are_refused() {
        let mut fault = parse(CPU);
        fault.inject = Injection::CpuBurn { threads_per_cpu: 9, nice: 19, quota_percent: None };
        assert!(fault.validate().unwrap_err().to_string().contains("threads_per_cpu"));
        fault.inject = Injection::CpuBurn { threads_per_cpu: 1, nice: 25, quota_percent: None };
        assert!(fault.validate().is_err());
    }

    #[test]
    fn domains_mechanisms_and_windows_are_checked() {
        let mut fault = parse(CPU);
        fault.domains = vec!["databases".to_owned()];
        assert!(fault.validate().is_err());
        let mut fault = parse(CPU);
        fault.mechanism = "gremlins".to_owned();
        assert!(fault.validate().is_err());
        let mut fault = parse(CPU);
        fault.tolerance.after_seconds = 901;
        assert!(fault.validate().is_err());
        let mut fault = parse(CPU);
        fault.workloads.clear();
        assert!(fault.validate().is_err());
        let mut fault = parse(CPU);
        fault.id = "Cpu".to_owned();
        assert!(fault.validate().is_err());
    }

    #[test]
    fn network_effects_pick_their_mechanism() {
        let mut fault = parse(CPU);
        fault.inject = Injection::NetworkLoss { percent: 5.0 };
        fault.mechanism = "network_loss".to_owned();
        fault.validate().unwrap();
        fault.inject = Injection::NetworkLoss { percent: 80.0 };
        assert!(fault.validate().is_err());
    }
}
