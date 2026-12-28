use std::fs;
use std::path::PathBuf;

use serde::Serialize;
use sysora_host::HostPaths;

use super::exec::{succeeds, which};
use crate::definition::{FaultFile, Injection};

const TOOLS: [&str; 9] =
    ["systemd-run", "systemctl", "unshare", "nsenter", "timeout", "mount", "touch", "tc", "ip"];

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Support {
    pub missing_tools: Vec<String>,
    pub user_units: bool,
    pub user_namespace: bool,
    pub traffic_control: bool,
    pub controllers: Vec<String>,
}

pub fn unit_controllers(paths: &HostPaths, uid: u32) -> Vec<String> {
    let path = paths
        .cgroup_root()
        .join(format!("user.slice/user-{uid}.slice/user@{uid}.service/cgroup.controllers"));
    fs::read_to_string(path)
        .map(|text| text.split_whitespace().map(str::to_owned).collect())
        .unwrap_or_default()
}

impl Support {
    pub fn probe(paths: &HostPaths, uid: u32) -> Self {
        let missing_tools: Vec<String> = TOOLS
            .iter()
            .filter(|tool| which(tool).is_none())
            .map(|tool| (*tool).to_owned())
            .collect();
        let present = |tool: &str| !missing_tools.iter().any(|name| name == tool);
        let user_units = present("systemd-run")
            && present("systemctl")
            && succeeds(
                "systemd-run",
                &["--user", "--quiet", "--collect", "--wait", "-p", "RuntimeMaxSec=5", "true"],
            );
        let user_namespace = present("unshare")
            && present("nsenter")
            && succeeds("unshare", &["--user", "--map-root-user", "--mount", "true"]);
        let traffic_control = user_namespace
            && present("tc")
            && present("ip")
            && succeeds(
                "unshare",
                &[
                    "--user",
                    "--map-root-user",
                    "--net",
                    "tc",
                    "qdisc",
                    "add",
                    "dev",
                    "lo",
                    "root",
                    "netem",
                    "delay",
                    "1ms",
                ],
            );
        Self {
            missing_tools,
            user_units,
            user_namespace,
            traffic_control,
            controllers: unit_controllers(paths, uid),
        }
    }

    pub fn has_controller(&self, name: &str) -> bool {
        self.controllers.iter().any(|controller| controller == name)
    }

    pub fn verdict(&self, fault: &FaultFile) -> Result<(), String> {
        let units = |controllers: &[&str]| -> Result<(), String> {
            if !self.user_units {
                return Err("user-level systemd units cannot be started".to_owned());
            }
            match controllers.iter().find(|name| !self.has_controller(name)) {
                Some(name) => {
                    Err(format!("the {name} controller is not delegated to the user manager"))
                }
                None => Ok(()),
            }
        };
        let namespace = |network: bool| -> Result<(), String> {
            if !self.user_namespace {
                return Err("an unprivileged user and mount namespace cannot be created".to_owned());
            }
            if network && !self.traffic_control {
                return Err(
                    "traffic control cannot be configured in an unprivileged network namespace"
                        .to_owned(),
                );
            }
            Ok(())
        };
        match fault.inject {
            Injection::CpuBurn { quota_percent: None, .. }
            | Injection::IoSaturation { .. }
            | Injection::DependencyFailure {} => units(&[]),
            Injection::CpuBurn { .. } | Injection::NoisyNeighbor { .. } => units(&["cpu"]),
            Injection::MemoryGrowth { .. }
            | Injection::MemoryPressure { .. }
            | Injection::MemoryThrash { .. }
            | Injection::OomKill { .. } => units(&["memory"]),
            Injection::ProcessExhaustion { .. } => units(&["pids"]),
            Injection::IoLimit { .. } => units(&["io"]),
            Injection::DescriptorExhaustion { .. } => Ok(()),
            Injection::DiskFill { .. }
            | Injection::InodeExhaustion { .. }
            | Injection::ReadOnlyRemount { .. } => namespace(false),
            Injection::NetworkDelay { .. }
            | Injection::NetworkLoss { .. }
            | Injection::NetworkBandwidth { .. } => namespace(true),
            Injection::HungMount {} => {
                Err("a hung mount needs a FUSE server, which the runner does not build".to_owned())
            }
        }
    }
}

pub fn unit_cgroup(uid: u32, unit: &str) -> PathBuf {
    PathBuf::from(format!(
        "user.slice/user-{uid}.slice/user@{uid}.service/app.slice/{unit}.service"
    ))
}

pub fn unit_pattern(uid: u32) -> String {
    format!("user.slice/user-{uid}.slice/user@{uid}.service/app.slice/sysora-lab-*")
}

#[cfg(test)]
mod tests {
    use std::fs;

    use sysora_host::HostPaths;

    use super::{Support, unit_cgroup, unit_controllers, unit_pattern};
    use crate::definition::FaultFile;

    fn fault(mechanism: &str, inject: &str) -> FaultFile {
        toml::from_str(&format!(
            "schema = 1\nid = \"x\"\ndescription = \"d\"\nmechanism = \"{mechanism}\"\n\
             domains = [\"cpu\"]\nworkloads = [\"cpu\"]\nminimum_fault_seconds = 20\n\
             [tolerance]\nbefore_seconds = 5\nafter_seconds = 30\n[inject]\n{inject}\n"
        ))
        .unwrap()
    }

    fn support(user_units: bool, user_namespace: bool, controllers: &[&str]) -> Support {
        Support {
            missing_tools: Vec::new(),
            user_units,
            user_namespace,
            traffic_control: user_namespace,
            controllers: controllers.iter().map(|name| (*name).to_owned()).collect(),
        }
    }

    #[test]
    fn controllers_are_read_from_the_user_manager() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("sys/fs/cgroup/user.slice/user-1000.slice/user@1000.service/cgroup.controllers");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "cpu memory pids\n").unwrap();
        let found = unit_controllers(&HostPaths::under(dir.path()), 1000);
        assert_eq!(found, ["cpu", "memory", "pids"]);
        assert_eq!(unit_controllers(&HostPaths::under(dir.path()), 1), Vec::<String>::new());
    }

    #[test]
    fn an_io_limit_needs_the_io_controller() {
        let limit =
            fault("io_limit", "kind = \"io-limit\"\nread_mib = 64\nbytes_per_second = 1048576");
        let reason = support(true, true, &["cpu", "memory", "pids"]).verdict(&limit).unwrap_err();
        assert!(reason.contains("io controller"));
        assert!(support(true, true, &["io"]).verdict(&limit).is_ok());
    }

    #[test]
    fn a_namespace_fault_needs_the_user_namespace() {
        let fill = fault("disk_fill", "kind = \"disk-fill\"\npattern = \"linear\"\nsize_mib = 64");
        assert!(support(true, false, &[]).verdict(&fill).is_err());
        assert!(support(false, true, &[]).verdict(&fill).is_ok());
    }

    #[test]
    fn a_unit_fault_needs_user_units_and_the_controller() {
        let oom = fault("oom_kill", "kind = \"oom-kill\"\nlimit_mib = 64\nallocate_mib = 128");
        assert!(support(false, true, &["memory"]).verdict(&oom).is_err());
        assert!(support(true, true, &["cpu"]).verdict(&oom).is_err());
        assert!(support(true, true, &["memory"]).verdict(&oom).is_ok());
    }

    #[test]
    fn a_hung_mount_is_never_supported() {
        let hung = fault("hung_mount", "kind = \"hung-mount\"");
        assert!(support(true, true, &["cpu", "memory", "pids", "io"]).verdict(&hung).is_err());
    }

    #[test]
    fn unit_paths_follow_the_user_manager_layout() {
        assert_eq!(
            unit_cgroup(1000, "sysora-lab-a-f0-cpu").to_string_lossy(),
            "user.slice/user-1000.slice/user@1000.service/app.slice/sysora-lab-a-f0-cpu.service"
        );
        assert!(unit_pattern(7).ends_with("app.slice/sysora-lab-*"));
    }
}
