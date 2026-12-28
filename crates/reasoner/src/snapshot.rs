use std::fs;
use std::io;
use std::path::Path;

use sysora_graph::Unavailable;
use sysora_host::HostPaths;
use sysora_probes::{HostFs, Runner, Usage, UsageSource};
use tempfile::TempDir;

const FILESYSTEM_UNITS: u64 = 1_000_000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CgroupSnapshot {
    pub memory_current: Option<u64>,
    pub memory_max: Option<u64>,
    pub memory_max_events: Option<u64>,
    pub oom_kills: Option<u64>,
    pub memory_pressure: Option<f64>,
    pub cpu_pressure: Option<f64>,
    pub io_pressure: Option<f64>,
    pub throttled_periods: Option<u64>,
    pub periods: Option<u64>,
    pub pids_current: Option<u64>,
    pub pids_max: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HostSnapshot {
    pub cgroup_path: Option<String>,
    pub cgroup: CgroupSnapshot,
    pub memory_total_kib: Option<u64>,
    pub memory_available_kib: Option<u64>,
    pub cpu_pressure: Option<f64>,
    pub memory_pressure: Option<f64>,
    pub io_pressure: Option<f64>,
    pub runnable: Option<u64>,
    pub cpus: Option<u32>,
    pub in_flight: Option<u64>,
    pub file_handles: Option<(u64, u64)>,
    pub conntrack: Option<(u64, u64)>,
    pub used_basis_points: Option<u32>,
    pub inodes_used_basis_points: Option<u32>,
}

pub fn pressure_text(some_avg10: f64) -> String {
    format!(
        "some avg10={some_avg10:.2} avg60=0.00 avg300=0.00 total=1\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=1\n"
    )
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn basis_points(percent: f64) -> u32 {
    (percent * 100.0).round().clamp(0.0, 10_000.0) as u32
}

#[derive(Debug)]
struct FixedUsage(Option<Usage>);

impl UsageSource for FixedUsage {
    fn usage(&self, _: &Path) -> Result<Usage, Unavailable> {
        self.0.ok_or(Unavailable::Absent)
    }
}

#[derive(Debug)]
pub struct Materialized {
    dir: TempDir,
    usage: Option<Usage>,
}

impl Materialized {
    pub fn paths(&self) -> HostPaths {
        HostPaths::under(self.dir.path())
    }

    pub fn runner(&self) -> Runner {
        Runner::new(HostFs::with_usage(self.paths(), Box::new(FixedUsage(self.usage))), Vec::new())
    }
}

fn put(root: &Path, relative: &str, text: &str) -> io::Result<()> {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, text)
}

fn put_number(root: &Path, relative: &str, value: Option<u64>) -> io::Result<()> {
    value.map_or(Ok(()), |number| put(root, relative, &format!("{number}\n")))
}

fn put_pressure(root: &Path, relative: &str, value: Option<f64>) -> io::Result<()> {
    value.map_or(Ok(()), |some| put(root, relative, &pressure_text(some)))
}

impl HostSnapshot {
    pub fn materialize(&self) -> io::Result<Materialized> {
        let dir = TempDir::new()?;
        let root = dir.path();
        if let Some(path) = &self.cgroup_path {
            let base = format!("sys/fs/cgroup/{path}");
            fs::create_dir_all(root.join(&base))?;
            let cgroup = &self.cgroup;
            put_number(root, &format!("{base}/memory.current"), cgroup.memory_current)?;
            put_number(root, &format!("{base}/memory.max"), cgroup.memory_max)?;
            let mut events = Vec::new();
            if let Some(count) = cgroup.memory_max_events {
                events.push(format!("max {count}"));
            }
            if let Some(count) = cgroup.oom_kills {
                events.push(format!("oom_kill {count}"));
            }
            if !events.is_empty() {
                put(root, &format!("{base}/memory.events"), &format!("{}\n", events.join("\n")))?;
            }
            put_pressure(root, &format!("{base}/memory.pressure"), cgroup.memory_pressure)?;
            put_pressure(root, &format!("{base}/cpu.pressure"), cgroup.cpu_pressure)?;
            put_pressure(root, &format!("{base}/io.pressure"), cgroup.io_pressure)?;
            if let (Some(throttled), Some(periods)) = (cgroup.throttled_periods, cgroup.periods) {
                put(
                    root,
                    &format!("{base}/cpu.stat"),
                    &format!("usage_usec 1\nnr_periods {periods}\nnr_throttled {throttled}\n"),
                )?;
            }
            put_number(root, &format!("{base}/pids.current"), cgroup.pids_current)?;
            put_number(root, &format!("{base}/pids.max"), cgroup.pids_max)?;
        }
        if let (Some(total), Some(available)) = (self.memory_total_kib, self.memory_available_kib) {
            put(
                root,
                "proc/meminfo",
                &format!("MemTotal: {total} kB\nMemAvailable: {available} kB\n"),
            )?;
        }
        put_pressure(root, "proc/pressure/cpu", self.cpu_pressure)?;
        put_pressure(root, "proc/pressure/memory", self.memory_pressure)?;
        put_pressure(root, "proc/pressure/io", self.io_pressure)?;
        if let Some(runnable) = self.runnable {
            put(root, "proc/loadavg", &format!("1.00 1.00 1.00 {runnable}/300 99\n"))?;
        }
        if let Some(cpus) = self.cpus {
            let last = cpus.saturating_sub(1);
            put(root, "sys/devices/system/cpu/online", &format!("0-{last}\n"))?;
        }
        if let Some(in_flight) = self.in_flight {
            put(
                root,
                "proc/diskstats",
                &format!("8 0 sda 1 0 1 1 1 0 1 1 {in_flight} 500 1 0 0 0 0 0 0\n"),
            )?;
        }
        if let Some((used, max)) = self.file_handles {
            put(root, "proc/sys/fs/file-nr", &format!("{used}\t0\t{max}\n"))?;
        }
        if let Some((count, max)) = self.conntrack {
            put(root, "proc/sys/net/netfilter/nf_conntrack_count", &format!("{count}\n"))?;
            put(root, "proc/sys/net/netfilter/nf_conntrack_max", &format!("{max}\n"))?;
        }
        let usage =
            self.used_basis_points.zip(self.inodes_used_basis_points).map(|(used, inodes)| {
                let free =
                    |basis: u32| FILESYSTEM_UNITS - FILESYSTEM_UNITS * u64::from(basis) / 10_000;
                Usage {
                    total_bytes: FILESYSTEM_UNITS,
                    available_bytes: free(used),
                    total_inodes: FILESYSTEM_UNITS,
                    available_inodes: free(inodes),
                }
            });
        Ok(Materialized { dir, usage })
    }
}

#[cfg(test)]
mod tests {
    use sysora_probes::{ProbeState, Request};
    use sysora_telemetry::Timestamp;

    use super::{CgroupSnapshot, HostSnapshot, basis_points};

    #[test]
    fn what_is_not_recorded_is_absent_and_not_zero() {
        let snapshot = HostSnapshot {
            memory_total_kib: Some(1_000),
            memory_available_kib: Some(10),
            ..HostSnapshot::default()
        };
        let host = snapshot.materialize().unwrap();
        let runner = host.runner();
        let memory = runner.run(&Request::HostMemory, Timestamp::from_unix_millis(1));
        assert_eq!(memory.state, ProbeState::Observed);
        let pressure = runner.run(&Request::HostPressure, Timestamp::from_unix_millis(1));
        assert_ne!(pressure.state, ProbeState::Observed);
        let disks = runner.run(&Request::DiskActivity, Timestamp::from_unix_millis(1));
        assert_ne!(disks.state, ProbeState::Observed);
    }

    #[test]
    fn a_cgroup_directory_only_holds_the_files_that_were_recorded() {
        let snapshot = HostSnapshot {
            cgroup_path: Some("system.slice/app.service".to_owned()),
            cgroup: CgroupSnapshot {
                memory_current: Some(900),
                memory_max: Some(1_000),
                ..CgroupSnapshot::default()
            },
            ..HostSnapshot::default()
        };
        let host = snapshot.materialize().unwrap();
        let base = host.paths().cgroup_root().join("system.slice/app.service");
        assert!(base.join("memory.current").exists());
        assert!(!base.join("memory.events").exists());
        assert!(!base.join("pids.current").exists());
    }

    #[test]
    fn percent_converts_to_clamped_basis_points() {
        assert_eq!(basis_points(97.25), 9_725);
        assert_eq!(basis_points(-4.0), 0);
        assert_eq!(basis_points(140.0), 10_000);
    }
}
