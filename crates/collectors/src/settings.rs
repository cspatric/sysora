use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};
use sysora_telemetry::{CapabilityState, Reason, ReasonCode, Timestamp};

use crate::{
    CgroupCollector, CgroupSettings, Collector, CollectorSet, ConntrackCollector, CostClass,
    CpuCollector, CpuCoresCollector, CpuCoresSettings, DiskCollector, DiskDepthCollector,
    DiskSettings, FilesystemCollector, FilesystemSettings, GitChangesCollector, GitSettings,
    HardwareCollector, HttpChecksCollector, HttpChecksSettings, JournalSettings,
    KernelLogCollector, KernelLogSettings, LimitsCollector, LoadCollector, MemoryCollector,
    MemoryDepthCollector, NetworkCollector, NetworkDepthCollector, NetworkSettings,
    PressureCollector, ProcessCollector, ProcessSettings, RaidCollector, SockDiagCollector,
    SockDiagSettings, SocketsCollector, SystemdUnitsSettings, TcpCollector, UnitsCollector,
    UnitsSettings, UptimeCollector, VmstatCollector,
};

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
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

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OptionalKind {
    MemoryDepth,
    CpuCores,
    DiskDepth,
    Raid,
    KernelLog,
    NetworkDepth,
    Sockets,
    Conntrack,
    Units,
    Hardware,
    HttpChecks,
    GitChanges,
    SystemdUnits,
    Journal,
    SockDiag,
}

impl OptionalKind {
    pub const ALL: [Self; 15] = [
        Self::MemoryDepth,
        Self::CpuCores,
        Self::DiskDepth,
        Self::Raid,
        Self::KernelLog,
        Self::NetworkDepth,
        Self::Sockets,
        Self::Conntrack,
        Self::Units,
        Self::Hardware,
        Self::HttpChecks,
        Self::GitChanges,
        Self::SystemdUnits,
        Self::Journal,
        Self::SockDiag,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MemoryDepth => "memory-depth",
            Self::CpuCores => "cpu-cores",
            Self::DiskDepth => "disk-depth",
            Self::Raid => "raid",
            Self::KernelLog => "kernel-log",
            Self::NetworkDepth => "network-depth",
            Self::Sockets => "sockets",
            Self::Conntrack => "conntrack",
            Self::Units => "units",
            Self::Hardware => "hardware",
            Self::HttpChecks => "http-checks",
            Self::GitChanges => "git-changes",
            Self::SystemdUnits => "systemd-units",
            Self::Journal => "journal",
            Self::SockDiag => "sock-diag",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == name)
    }

    pub const fn cost(self) -> CostClass {
        match self {
            Self::MemoryDepth
            | Self::CpuCores
            | Self::DiskDepth
            | Self::Raid
            | Self::KernelLog
            | Self::NetworkDepth
            | Self::Sockets
            | Self::Conntrack
            | Self::Units
            | Self::Hardware
            | Self::HttpChecks
            | Self::GitChanges => CostClass::C1,
            Self::SockDiag => CostClass::C2,
            Self::SystemdUnits | Self::Journal => CostClass::C3,
        }
    }
}

impl fmt::Display for OptionalKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CollectorsSettings {
    pub enabled: BTreeSet<CollectorKind>,
    pub optional: BTreeSet<OptionalKind>,
    pub filesystem: FilesystemSettings,
    pub disk: DiskSettings,
    pub network: NetworkSettings,
    pub cgroup: CgroupSettings,
    pub cpu_cores: CpuCoresSettings,
    pub kernel_log: KernelLogSettings,
    pub units: UnitsSettings,
    pub systemd_units: SystemdUnitsSettings,
    pub journal: JournalSettings,
    pub sock_diag: SockDiagSettings,
    pub http_checks: HttpChecksSettings,
    pub git: GitSettings,
    pub process: ProcessSettings,
}

impl Default for CollectorsSettings {
    fn default() -> Self {
        Self {
            enabled: CollectorKind::ALL.into_iter().collect(),
            optional: BTreeSet::new(),
            filesystem: FilesystemSettings::default(),
            disk: DiskSettings::default(),
            network: NetworkSettings::default(),
            cgroup: CgroupSettings::default(),
            cpu_cores: CpuCoresSettings::default(),
            kernel_log: KernelLogSettings::default(),
            units: UnitsSettings::default(),
            systemd_units: SystemdUnitsSettings::default(),
            journal: JournalSettings::default(),
            sock_diag: SockDiagSettings::default(),
            http_checks: HttpChecksSettings::default(),
            git: GitSettings::default(),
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
        for kind in OptionalKind::ALL {
            if self.optional.contains(&kind) {
                set.push_classified(self.optional_collector(kind), kind.cost());
            }
        }
        set
    }

    fn optional_collector(&self, kind: OptionalKind) -> Box<dyn Collector> {
        match kind {
            OptionalKind::MemoryDepth => Box::new(MemoryDepthCollector::new()),
            OptionalKind::CpuCores => Box::new(CpuCoresCollector::new(self.cpu_cores.clone())),
            OptionalKind::DiskDepth => Box::new(DiskDepthCollector::new(self.disk.clone())),
            OptionalKind::Raid => Box::new(RaidCollector::new()),
            OptionalKind::KernelLog => Box::new(KernelLogCollector::new(self.kernel_log.clone())),
            OptionalKind::NetworkDepth => Box::new(NetworkDepthCollector::new()),
            OptionalKind::Sockets => Box::new(SocketsCollector::new()),
            OptionalKind::Conntrack => Box::new(ConntrackCollector::new()),
            OptionalKind::Units => Box::new(UnitsCollector::new(self.units.clone())),
            OptionalKind::Hardware => Box::new(HardwareCollector::new()),
            OptionalKind::HttpChecks => {
                Box::new(HttpChecksCollector::new(self.http_checks.clone()))
            }
            OptionalKind::GitChanges => Box::new(GitChangesCollector::new(self.git.clone())),
            OptionalKind::SystemdUnits => crate::systemd_units::build(&self.systemd_units),
            OptionalKind::Journal => crate::journal::build(&self.journal),
            OptionalKind::SockDiag => Box::new(SockDiagCollector::new(self.sock_diag.clone())),
        }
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

    use super::{CollectorKind, CollectorsSettings, OptionalKind};

    #[test]
    fn every_collector_is_enabled_by_default() {
        let settings = CollectorsSettings::default();
        assert_eq!(settings.enabled.len(), CollectorKind::ALL.len());
        assert_eq!(settings.build().len(), 13);
    }

    #[test]
    fn no_optional_collector_runs_by_default_and_none_is_declared() {
        let settings = CollectorsSettings::default();
        assert!(settings.optional.is_empty());
        assert_eq!(settings.build().capabilities().sources().count(), 0);
    }

    #[test]
    fn an_optional_collector_is_built_after_the_core_ones_when_listed() {
        let settings: CollectorsSettings = toml::from_str("optional = [\"memory-depth\"]").unwrap();
        let set = settings.build();
        assert_eq!(set.len(), 14);
        let names: Vec<&str> = set.status().iter().map(|status| status.name).collect();
        assert_eq!(names.last(), Some(&"memory-depth"));
        assert_eq!(set.capabilities().sources().count(), 0);
    }

    #[test]
    fn optional_collectors_are_independent_of_the_enabled_list() {
        let settings: CollectorsSettings =
            toml::from_str("enabled = [\"cpu\"]\noptional = [\"memory-depth\"]").unwrap();
        let names: Vec<&str> = settings.build().status().iter().map(|status| status.name).collect();
        assert_eq!(names, ["cpu", "memory-depth"]);
    }

    #[test]
    fn every_optional_kind_is_built_under_its_own_name() {
        let settings = CollectorsSettings {
            optional: OptionalKind::ALL.into_iter().collect(),
            ..CollectorsSettings::default()
        };
        let names: Vec<&str> =
            settings.build().status().iter().map(|status| status.name).skip(13).collect();
        let expected: Vec<&str> = OptionalKind::ALL.iter().map(|kind| kind.as_str()).collect();
        assert_eq!(names, expected);
        for kind in OptionalKind::ALL {
            assert_eq!(serde_json::to_string(&kind).unwrap(), format!("\"{kind}\""));
        }
    }

    #[test]
    fn unknown_optional_collectors_are_rejected() {
        assert!(toml::from_str::<CollectorsSettings>("optional = [\"gpu\"]").is_err());
        assert!(toml::from_str::<CollectorsSettings>("optional = [\"memory\"]").is_err());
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
