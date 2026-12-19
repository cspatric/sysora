use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};
use sysora_telemetry::{CapabilityState, Reason, ReasonCode, Timestamp};

use crate::{
    CgroupCollector, CgroupSettings, Collector, CollectorSet, CpuCollector, DiskCollector,
    DiskSettings, FilesystemCollector, FilesystemSettings, LimitsCollector, LoadCollector,
    MemoryCollector, NetworkCollector, NetworkSettings, PressureCollector, ProcessCollector,
    ProcessSettings, TcpCollector, UptimeCollector, VmstatCollector,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CollectorKind {
    Memory,
    Vmstat,
    Pressure,
    Load,
    Uptime,
    Cpu,
    Filesystem,
    Disk,
    Network,
    Tcp,
    Limits,
    Cgroup,
    Process,
}

impl CollectorKind {
    pub const ALL: [Self; 13] = [
        Self::Memory,
        Self::Vmstat,
        Self::Pressure,
        Self::Load,
        Self::Uptime,
        Self::Cpu,
        Self::Filesystem,
        Self::Disk,
        Self::Network,
        Self::Tcp,
        Self::Limits,
        Self::Cgroup,
        Self::Process,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Memory => "memory",
            Self::Vmstat => "vmstat",
            Self::Pressure => "pressure",
            Self::Load => "load",
            Self::Uptime => "uptime",
            Self::Cpu => "cpu",
            Self::Filesystem => "filesystem",
            Self::Disk => "disk",
            Self::Network => "network",
            Self::Tcp => "tcp",
            Self::Limits => "limits",
            Self::Cgroup => "cgroup",
            Self::Process => "process",
        }
    }
}

impl fmt::Display for CollectorKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CollectorsSettings {
    pub enabled: BTreeSet<CollectorKind>,
    pub filesystem: FilesystemSettings,
    pub disk: DiskSettings,
    pub network: NetworkSettings,
    pub cgroup: CgroupSettings,
    pub process: ProcessSettings,
}

impl Default for CollectorsSettings {
    fn default() -> Self {
        Self {
            enabled: CollectorKind::ALL.into_iter().collect(),
            filesystem: FilesystemSettings::default(),
            disk: DiskSettings::default(),
            network: NetworkSettings::default(),
            cgroup: CgroupSettings::default(),
            process: ProcessSettings::default(),
        }
    }
}

impl CollectorsSettings {
    pub fn build(&self) -> CollectorSet {
        let mut set = CollectorSet::new();
        let at = Timestamp::now();
        for kind in CollectorKind::ALL {
            if self.enabled.contains(&kind) {
                set.push(self.collector(kind));
            } else {
                let reason =
                    Reason::new(ReasonCode::DisabledByConfiguration, "not listed in enabled");
                set.declare(kind.as_str(), CapabilityState::Disabled, reason, at);
            }
        }
        set
    }

    fn collector(&self, kind: CollectorKind) -> Box<dyn Collector> {
        match kind {
            CollectorKind::Memory => Box::new(MemoryCollector::new()),
            CollectorKind::Vmstat => Box::new(VmstatCollector::new()),
            CollectorKind::Pressure => Box::new(PressureCollector::new()),
            CollectorKind::Load => Box::new(LoadCollector::new()),
            CollectorKind::Uptime => Box::new(UptimeCollector::new()),
            CollectorKind::Cpu => Box::new(CpuCollector::new()),
            CollectorKind::Filesystem => {
                Box::new(FilesystemCollector::new(self.filesystem.clone()))
            }
            CollectorKind::Disk => Box::new(DiskCollector::new(self.disk.clone())),
            CollectorKind::Network => Box::new(NetworkCollector::new(self.network.clone())),
            CollectorKind::Tcp => Box::new(TcpCollector::new()),
            CollectorKind::Limits => Box::new(LimitsCollector::new()),
            CollectorKind::Cgroup => Box::new(CgroupCollector::new(self.cgroup.clone())),
            CollectorKind::Process => Box::new(ProcessCollector::configured(self.process.clone())),
        }
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::{CapabilityState, ReasonCode};

    use super::{CollectorKind, CollectorsSettings};

    #[test]
    fn every_collector_is_enabled_by_default() {
        let settings = CollectorsSettings::default();
        assert_eq!(settings.enabled.len(), CollectorKind::ALL.len());
        assert_eq!(settings.build().len(), 13);
    }

    #[test]
    fn collectors_left_out_are_declared_disabled_and_never_run() {
        let settings: CollectorsSettings =
            toml::from_str("enabled = [\"cpu\", \"memory\"]").unwrap();
        let set = settings.build();
        assert_eq!(set.len(), 2);
        let capabilities = set.capabilities();
        assert_eq!(capabilities.sources().count(), 11);
        let status = capabilities.source("disk").unwrap();
        assert_eq!(status.state, CapabilityState::Disabled);
        assert_eq!(
            status.reason.as_ref().map(|reason| reason.code),
            Some(ReasonCode::DisabledByConfiguration)
        );
        assert!(capabilities.source("cpu").is_none());
    }

    #[test]
    fn a_fully_enabled_set_declares_nothing() {
        let set = CollectorsSettings::default().build();
        assert_eq!(set.capabilities().sources().count(), 0);
    }

    #[test]
    fn built_collectors_follow_the_kind_order_and_names() {
        let names: Vec<&str> = CollectorsSettings::default()
            .build()
            .status()
            .iter()
            .map(|status| status.name)
            .collect();
        let expected: Vec<&str> = CollectorKind::ALL.iter().map(|kind| kind.as_str()).collect();
        assert_eq!(names, expected);
    }

    #[test]
    fn kinds_serialize_in_kebab_case_matching_their_names() {
        for kind in CollectorKind::ALL {
            assert_eq!(serde_json::to_string(&kind).unwrap(), format!("\"{kind}\""));
        }
    }

    #[test]
    fn a_subset_can_be_enabled_and_tuned() {
        let settings: CollectorsSettings = toml::from_str(
            r#"
            enabled = ["cpu", "memory", "cgroup"]

            [cgroup]
            include_self = false
            paths = ["system.slice/docker.service"]

            [filesystem]
            max_mounts = 8
            "#,
        )
        .unwrap();
        assert_eq!(settings.cgroup.paths, ["system.slice/docker.service"]);
        assert!(!settings.cgroup.include_self);
        assert_eq!(settings.filesystem.max_mounts, 8);
        assert_eq!(settings.filesystem.mounts_file, "self/mounts");
        let names: Vec<&str> = settings.build().status().iter().map(|status| status.name).collect();
        assert_eq!(names, ["memory", "cpu", "cgroup"]);
    }

    #[test]
    fn the_process_scan_is_configured_in_its_own_table_and_validated_by_the_caller() {
        assert!(!CollectorsSettings::default().process.scan);
        let settings: CollectorsSettings =
            toml::from_str("[process]\nscan = true\ntop_k = 5\nmax_reads = 100").unwrap();
        assert!(settings.process.scan);
        assert_eq!(settings.process.top_k, 5);
        assert_eq!(settings.process.validate(), Ok(()));
        assert!(toml::from_str::<CollectorsSettings>("[process]\nscna = true").is_err());
    }

    #[test]
    fn disabling_everything_builds_an_empty_set() {
        let settings: CollectorsSettings = toml::from_str("enabled = []").unwrap();
        assert!(settings.build().is_empty());
    }

    #[test]
    fn unknown_keys_and_collectors_are_rejected() {
        assert!(toml::from_str::<CollectorsSettings>("enabeld = []").is_err());
        assert!(toml::from_str::<CollectorsSettings>("enabled = [\"gpu\"]").is_err());
        assert!(toml::from_str::<CollectorsSettings>("[disk]\nunknown = 1").is_err());
    }

    #[test]
    fn settings_round_trip_through_toml() {
        let settings = CollectorsSettings::default();
        let text = toml::to_string(&settings).unwrap();
        assert_eq!(toml::from_str::<CollectorsSettings>(&text).unwrap(), settings);
    }
}
