use std::fs;
use std::path::Path;

use sysora_agent::ModelsConfig;
use sysora_cloud::{Environment, Sources};
use sysora_collectors::{CollectorHealth, CollectorKind, CollectorStatus, CollectorsSettings};
use sysora_host::HostPaths;
use sysora_models::{MemoryBudget, ModelPack};
use sysora_telemetry::Timestamp;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Readiness {
    Ready,
    Limited(String),
    Unavailable(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CollectorReport {
    pub kind: CollectorKind,
    pub readiness: Readiness,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ContainerGroup {
    pub label: &'static str,
    pub pattern: String,
    pub count: usize,
    pub docker: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Scan {
    pub environment: String,
    pub collectors: Vec<CollectorReport>,
    pub models: String,
    pub containers: Vec<ContainerGroup>,
    pub docker_socket: bool,
}

struct Layout {
    label: &'static str,
    parent: &'static str,
    prefix: &'static str,
    suffix: &'static str,
    docker: bool,
}

const LAYOUTS: [Layout; 3] = [
    Layout {
        label: "Docker (systemd cgroups)",
        parent: "system.slice",
        prefix: "docker-",
        suffix: ".scope",
        docker: true,
    },
    Layout { label: "Docker (cgroupfs)", parent: "docker", prefix: "", suffix: "", docker: true },
    Layout {
        label: "Podman",
        parent: "machine.slice",
        prefix: "libpod-",
        suffix: ".scope",
        docker: false,
    },
];

impl Scan {
    pub(crate) fn run(
        paths: &HostPaths,
        models: &ModelsConfig,
        docker_socket: &Path,
        at: Timestamp,
    ) -> Self {
        let environment = Environment::detect(&Sources::from_process(paths.clone())).summary();
        let mut collectors = CollectorsSettings::default().build();
        crate::commands::snapshot::collect(&mut collectors, paths, at);
        let statuses = collectors.status();
        Self {
            environment,
            collectors: CollectorKind::ALL
                .into_iter()
                .map(|kind| CollectorReport { kind, readiness: readiness(kind, &statuses) })
                .collect(),
            models: describe_models(models),
            containers: detect_containers(&paths.cgroup_root()),
            docker_socket: docker_socket.exists(),
        }
    }

    pub(crate) fn runnable(&self) -> usize {
        self.collectors
            .iter()
            .filter(|report| !matches!(report.readiness, Readiness::Unavailable(_)))
            .count()
    }

    pub(crate) fn unavailable(&self) -> Vec<CollectorKind> {
        self.collectors
            .iter()
            .filter(|report| matches!(report.readiness, Readiness::Unavailable(_)))
            .map(|report| report.kind)
            .collect()
    }
}

pub(crate) const fn describe(kind: CollectorKind) -> &'static str {
    match kind {
        CollectorKind::Memory => "memory and swap use",
        CollectorKind::Vmstat => "OOM kills, major faults, swap paging, reclaim stalls",
        CollectorKind::Pressure => "pressure stall information for cpu, memory and io",
        CollectorKind::Load => "load averages and per-core load",
        CollectorKind::Uptime => "time since boot",
        CollectorKind::Cpu => "usage, iowait, steal, context switches, runnable tasks",
        CollectorKind::Filesystem => "size, free space and inodes of each mount",
        CollectorKind::Disk => "throughput, operations, busy time and latency per disk",
        CollectorKind::Network => "throughput, packets, errors and drops per interface",
        CollectorKind::Tcp => "connections, retransmits and resets",
        CollectorKind::Limits => "file handles, conntrack and task table fill levels",
        CollectorKind::Cgroup => "memory, cpu, pids and pressure of cgroups and containers",
        CollectorKind::Process => "the agent's own memory, cpu, files and threads",
    }
}

fn readiness(kind: CollectorKind, statuses: &[CollectorStatus]) -> Readiness {
    let Some(status) = statuses.iter().find(|status| status.name == kind.as_str()) else {
        return Readiness::Unavailable("it did not run".to_owned());
    };
    let detail = status
        .last_error
        .clone()
        .or_else(|| status.reason.as_ref().map(ToString::to_string))
        .unwrap_or_default();
    match status.health {
        CollectorHealth::Healthy => Readiness::Ready,
        CollectorHealth::Degraded => Readiness::Limited(detail),
        CollectorHealth::Unavailable => Readiness::Unavailable(detail),
    }
}

fn describe_models(models: &ModelsConfig) -> String {
    if !models.enabled {
        return "disabled in the configuration".to_owned();
    }
    match ModelPack::open(&models.dir) {
        Ok(pack) => {
            let report = pack.load(MemoryBudget::from_megabytes(models.memory_budget_mb));
            format!("{} loaded from {}", report.loaded.len(), models.dir.display())
        }
        Err(error) if error.is_missing() => {
            "none installed yet, statistical observers only".to_owned()
        }
        Err(error) => format!("unreadable: {error}"),
    }
}

fn detect_containers(cgroup_root: &Path) -> Vec<ContainerGroup> {
    LAYOUTS
        .iter()
        .filter_map(|layout| {
            let entries = fs::read_dir(cgroup_root.join(layout.parent)).ok()?;
            let count = entries
                .filter_map(Result::ok)
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                .filter(|entry| {
                    let name = entry.file_name();
                    let name = name.to_string_lossy();
                    name.starts_with(layout.prefix) && name.ends_with(layout.suffix)
                })
                .count();
            (count > 0).then(|| ContainerGroup {
                label: layout.label,
                pattern: format!("{}/{}*{}", layout.parent, layout.prefix, layout.suffix),
                count,
                docker: layout.docker,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use sysora_agent::ModelsConfig;
    use sysora_collectors::CollectorKind;
    use sysora_host::HostPaths;
    use sysora_telemetry::Timestamp;

    use super::{ContainerGroup, Readiness, Scan, describe};

    fn host_with_memory(dir: &Path) {
        fs::create_dir_all(dir.join("proc")).unwrap();
        fs::write(
            dir.join("proc/meminfo"),
            "MemTotal: 1000 kB\nMemAvailable: 500 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n",
        )
        .unwrap();
    }

    fn scan(dir: &Path) -> Scan {
        let models = ModelsConfig { dir: dir.join("models"), ..ModelsConfig::default() };
        Scan::run(
            &HostPaths::under(dir),
            &models,
            &dir.join("docker.sock"),
            Timestamp::from_unix_millis(1_000),
        )
    }

    fn readiness(scan: &Scan, kind: CollectorKind) -> &Readiness {
        &scan.collectors.iter().find(|report| report.kind == kind).unwrap().readiness
    }

    #[test]
    fn what_the_host_offers_is_told_apart_from_what_it_lacks() {
        let dir = tempfile::tempdir().unwrap();
        host_with_memory(dir.path());
        let scan = scan(dir.path());
        assert_eq!(scan.collectors.len(), CollectorKind::ALL.len());
        assert_eq!(readiness(&scan, CollectorKind::Memory), &Readiness::Ready);
        assert!(matches!(readiness(&scan, CollectorKind::Pressure), Readiness::Unavailable(_)));
        assert!(scan.runnable() >= 1);
        assert!(scan.unavailable().contains(&CollectorKind::Pressure));
        assert!(!scan.unavailable().contains(&CollectorKind::Memory));
    }

    #[test]
    fn a_missing_model_pack_is_described_not_reported_as_an_error() {
        let dir = tempfile::tempdir().unwrap();
        host_with_memory(dir.path());
        assert!(scan(dir.path()).models.starts_with("none installed yet"));
    }

    #[test]
    fn container_layouts_are_found_by_their_directories() {
        let dir = tempfile::tempdir().unwrap();
        host_with_memory(dir.path());
        let root = dir.path().join("sys/fs/cgroup");
        for name in ["docker-aaa.scope", "docker-bbb.scope", "ssh.service"] {
            fs::create_dir_all(root.join("system.slice").join(name)).unwrap();
        }
        fs::create_dir_all(root.join("machine.slice/libpod-ccc.scope")).unwrap();
        fs::write(root.join("machine.slice/libpod-file.scope"), "").unwrap();
        let scan = scan(dir.path());
        assert_eq!(scan.containers.len(), 2);
        assert_eq!(scan.containers[0].label, "Docker (systemd cgroups)");
        assert_eq!(scan.containers[0].pattern, "system.slice/docker-*.scope");
        assert_eq!(scan.containers[0].count, 2);
        assert!(scan.containers[0].docker);
        assert_eq!(scan.containers[1].label, "Podman");
        assert_eq!(scan.containers[1].count, 1);
        assert!(!scan.containers[1].docker);
    }

    #[test]
    fn the_cgroupfs_layout_is_followed_with_a_plain_wildcard() {
        let dir = tempfile::tempdir().unwrap();
        host_with_memory(dir.path());
        fs::create_dir_all(dir.path().join("sys/fs/cgroup/docker/0123abc")).unwrap();
        let scan = scan(dir.path());
        assert_eq!(scan.containers.len(), 1);
        assert_eq!(scan.containers[0].pattern, "docker/*");
    }

    #[test]
    fn a_host_without_containers_reports_none() {
        let dir = tempfile::tempdir().unwrap();
        host_with_memory(dir.path());
        assert_eq!(scan(dir.path()).containers, Vec::<ContainerGroup>::new());
    }

    #[test]
    fn the_docker_socket_is_noticed_when_it_exists() {
        let dir = tempfile::tempdir().unwrap();
        host_with_memory(dir.path());
        assert!(!scan(dir.path()).docker_socket);
        fs::write(dir.path().join("docker.sock"), "").unwrap();
        assert!(scan(dir.path()).docker_socket);
    }

    #[test]
    fn every_collector_has_a_description() {
        for kind in CollectorKind::ALL {
            assert!(!describe(kind).is_empty(), "{kind}");
        }
    }
}
