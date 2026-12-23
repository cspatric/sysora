use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::result::CgroupUsage;
use crate::settings::Limits;

const ROOT: &str = "/sys/fs/cgroup";
static COUNTER: AtomicU64 = AtomicU64::new(0);

pub(crate) struct Cgroup {
    path: PathBuf,
    pub notes: Vec<String>,
}

fn own_cgroup() -> Option<PathBuf> {
    let text = fs::read_to_string("/proc/self/cgroup").ok()?;
    let line = text.lines().find_map(|line| line.strip_prefix("0::"))?;
    Some(PathBuf::from(line.trim()))
}

fn read_number(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn stat_value(path: &Path, key: &str) -> Option<u64> {
    let text = fs::read_to_string(path).ok()?;
    text.lines().find_map(|line| {
        let (name, value) = line.split_once(' ')?;
        (name == key).then(|| value.trim().parse().ok()).flatten()
    })
}

impl Cgroup {
    pub(crate) fn create(limits: &Limits) -> Result<Self, String> {
        let own = own_cgroup().ok_or("the cgroup of this process is not readable")?;
        let parent = own.parent().ok_or("this process is in the root cgroup")?;
        let base = Path::new(ROOT).join(parent.strip_prefix("/").unwrap_or(parent));
        let name = format!(
            "sysora-sandbox-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let path = base.join(name);
        fs::create_dir(&path)
            .map_err(|error| format!("cannot create {}: {error}", path.display()))?;
        let mut cgroup = Self { path, notes: Vec::new() };
        let memory = limits.memory_bytes.to_string();
        let pids = limits.max_processes.to_string();
        for (file, value) in [
            ("memory.max", memory.as_str()),
            ("memory.swap.max", "0"),
            ("memory.oom.group", "1"),
            ("pids.max", pids.as_str()),
        ] {
            if let Err(error) = fs::write(cgroup.path.join(file), value) {
                cgroup.notes.push(format!("{file} could not be set: {error}"));
            }
        }
        if cgroup.notes.len() >= 3 {
            let notes = cgroup.notes.join("; ");
            cgroup.remove();
            return Err(notes);
        }
        Ok(cgroup)
    }

    pub(crate) fn add(&self, pid: u32) -> Result<(), String> {
        fs::write(self.path.join("cgroup.procs"), pid.to_string())
            .map_err(|error| format!("cannot move process {pid} into the cgroup: {error}"))
    }

    pub(crate) fn has_processes(&self) -> bool {
        fs::read_to_string(self.path.join("cgroup.procs")).is_ok_and(|text| !text.trim().is_empty())
    }

    pub(crate) fn kill(&self) -> bool {
        let had = self.has_processes();
        let _ = fs::write(self.path.join("cgroup.kill"), "1");
        had
    }

    pub(crate) fn usage(&self) -> CgroupUsage {
        CgroupUsage {
            memory_peak_bytes: read_number(&self.path.join("memory.peak")),
            pids_peak: read_number(&self.path.join("pids.peak")),
            cpu_usec: stat_value(&self.path.join("cpu.stat"), "usage_usec"),
            oom_kills: stat_value(&self.path.join("memory.events"), "oom_kill"),
        }
    }

    pub(crate) fn remove(&self) {
        for _ in 0..20 {
            if fs::remove_dir(&self.path).is_ok() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }
}

pub(crate) fn probe() -> Result<String, String> {
    let limits = Limits::default();
    let cgroup = Cgroup::create(&limits)?;
    let detail = if cgroup.notes.is_empty() {
        "memory and pids limits can be set".to_owned()
    } else {
        format!("partial: {}", cgroup.notes.join("; "))
    };
    cgroup.remove();
    Ok(detail)
}
