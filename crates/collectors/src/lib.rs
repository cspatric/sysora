#![doc = include_str!("../README.md")]

mod buffer;
mod cgroup;
mod conntrack;
mod container;
mod context;
mod cost;
mod cpu;
mod cpu_cores;
mod discover;
mod disk;
mod disk_depth;
mod error;
mod events;
mod filesystem;
mod git_changes;
mod glob;
mod hardware;
mod http_checks;
mod input;
mod journal;
pub mod kernel_log;
mod limits;
mod load;
mod math;
mod memory;
mod memory_depth;
pub mod metric;
mod net_depth;
mod net_table;
mod network;
#[cfg(any(test, not(all(feature = "dbus", feature = "journal", feature = "metrics-scrape"))))]
mod not_built;
pub mod optional_metric;
pub mod own;
mod parse;
mod percpu;
mod plan;
mod pressure;
mod probe;
mod process;
mod raid;
mod rate;
mod scan;
mod set;
mod settings;
mod sock_diag;
mod sockets;
mod sources_metric;
mod systemd_units;
mod tcp;
mod units;
mod uptime;
mod vmstat;
pub mod watch;
mod watch_cgroup;
mod watch_netlink;
mod watch_process;

#[cfg(test)]
mod testing;

pub use cgroup::{CgroupCollector, CgroupSettings};
pub use conntrack::ConntrackCollector;
pub use container::ContainerNamesSettings;
pub use context::{CollectContext, Collector, Note, Notes};
pub use cost::{CostClass, UnknownCostClass};
pub use cpu::CpuCollector;
pub use cpu_cores::{CpuCoresCollector, CpuCoresSettings};
pub use discover::{DiscoveryProblem, DiscoverySettings};
pub use disk::{DiskCollector, DiskSettings};
pub use disk_depth::DiskDepthCollector;
pub use error::CollectError;
pub use events::HostEvent;
pub use filesystem::{FilesystemCollector, FilesystemSettings};
pub use git_changes::{GitChangesCollector, GitRepository, GitSettings};
pub use hardware::HardwareCollector;
pub use http_checks::{EndpointError, HttpChecksCollector, HttpChecksSettings, HttpEndpoint};
#[cfg(feature = "journal")]
pub use journal::JournalCollector;
pub use journal::{JournalEvent, JournalSettings};
pub use kernel_log::{KernelLogCollector, KernelLogSettings};
pub use limits::LimitsCollector;
pub use load::LoadCollector;
pub use memory::MemoryCollector;
pub use memory_depth::MemoryDepthCollector;
pub use metric::catalog;
pub use net_depth::NetworkDepthCollector;
pub use network::{NetworkCollector, NetworkSettings};
pub use optional_metric::optional_catalog;
pub use plan::{Pause, PausedSource, SourcePlan, SourceRun};
pub use pressure::PressureCollector;
pub use process::ProcessCollector;
pub use raid::RaidCollector;
pub use rate::{RateTracker, Step};
pub use scan::{ProcessSettings, ProcessSettingsProblem};
pub use set::{
    CapabilityChange, CappedSource, CollectionReport, CollectorFailure, CollectorHealth,
    CollectorSet, CollectorStatus, Discontinuity,
};
pub use settings::{CollectorKind, CollectorsSettings, OptionalKind};
pub use sock_diag::{SockDiagCollector, SockDiagSettings};
pub use sockets::SocketsCollector;
#[cfg(feature = "dbus")]
pub use systemd_units::SystemdUnitsCollector;
pub use systemd_units::SystemdUnitsSettings;
pub use tcp::TcpCollector;
pub use units::{UnitsCollector, UnitsSettings};
pub use uptime::UptimeCollector;
pub use vmstat::VmstatCollector;
pub use watch_cgroup::{
    CgroupLifecycleSource, LifecycleCounts, LifecycleSnapshot, MAX_LIFECYCLE_PARENTS, ParentCounts,
};
pub use watch_netlink::{
    NetlinkSource, RTMGRP_IPV4_ROUTE, RTMGRP_IPV6_ROUTE, RTMGRP_LINK, netlink_sources,
};
pub use watch_process::{
    PROCESS_EVENTS_GROUP, ProcessCounts, ProcessLifecycleCounts, ProcessLifecycleSource,
};
