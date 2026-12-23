use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use sysora_host::HostPaths;

use super::expect::{Expected, expectations};
use super::identity::Identity;
use super::scrub::{leaks, scrub};
use crate::LabError;

const FILE_LIMIT: u64 = 1024 * 1024;
const SCRUBBED_CGROUP: &str = "user.slice/lab.scope";
const PROC_FILES: [&str; 17] = [
    "stat",
    "meminfo",
    "loadavg",
    "uptime",
    "vmstat",
    "diskstats",
    "pressure/cpu",
    "pressure/memory",
    "pressure/io",
    "net/dev",
    "net/snmp",
    "net/netstat",
    "sys/fs/file-nr",
    "sys/kernel/pid_max",
    "sys/kernel/threads-max",
    "sys/kernel/osrelease",
    "self/mounts",
];
const PROC_SELF: [&str; 3] = ["self/status", "self/statm", "self/stat"];
const CGROUP_FILES: [&str; 9] = [
    "cpu.stat",
    "cpu.max",
    "memory.current",
    "memory.max",
    "memory.events",
    "memory.stat",
    "pids.current",
    "pids.max",
    "cgroup.events",
];
const FD_FILES: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Captured {
    pub files: usize,
    pub skipped: Vec<String>,
}

fn read_bounded(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > FILE_LIMIT {
        return None;
    }
    fs::read_to_string(path).ok()
}

struct Writer<'a> {
    tree: PathBuf,
    identity: &'a Identity,
    files: usize,
    skipped: Vec<String>,
}

impl Writer<'_> {
    fn put(&mut self, relative: &str, source: &Path) {
        let Some(text) = read_bounded(source) else {
            self.skipped.push(relative.to_owned());
            return;
        };
        let text = if relative.ends_with("/mounts") { filter_mounts(&text) } else { text };
        self.put_text(relative, &scrub(&text, self.identity));
    }

    fn put_text(&mut self, relative: &str, text: &str) {
        let target = self.tree.join(relative);
        if let Some(parent) = target.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if fs::write(&target, text).is_ok() {
            self.files += 1;
        } else {
            self.skipped.push(relative.to_owned());
        }
    }
}

const PRIVATE_MOUNTS: [&str; 7] =
    ["/snap/", "/var/snap", "/home", "/mnt", "/media", "/var/lib", "/run/"];

pub fn filter_mounts(text: &str) -> String {
    let mut kept = String::new();
    for line in text.lines() {
        let mount = line.split_whitespace().nth(1).unwrap_or_default();
        let device = line.split_whitespace().next().unwrap_or_default();
        let private = PRIVATE_MOUNTS.iter().any(|prefix| mount.starts_with(prefix))
            || device.starts_with("/dev/loop")
            || device == "nsfs";
        if !private {
            kept.push_str(line);
            kept.push('\n');
        }
    }
    kept
}

fn block_devices(diskstats: &str) -> Vec<String> {
    diskstats
        .lines()
        .filter_map(|line| line.split_whitespace().nth(2).map(str::to_owned))
        .filter(|name| !name.starts_with("loop") && !name.starts_with("ram"))
        .take(32)
        .collect()
}

pub fn capture(
    paths: &HostPaths,
    out: &Path,
    name: &str,
    note: &str,
) -> Result<Captured, LabError> {
    let identity = Identity::of_this_host(paths);
    let tree = out.join("tree");
    fs::create_dir_all(&tree).map_err(|error| LabError::io(&tree, error))?;
    let mut writer =
        Writer { tree: tree.clone(), identity: &identity, files: 0, skipped: Vec::new() };
    for relative in PROC_FILES.iter().chain(PROC_SELF.iter()) {
        writer.put(&format!("proc/{relative}"), &paths.proc_path(relative));
    }
    writer.put("sys/devices/system/cpu/online", &paths.sys_path("devices/system/cpu/online"));
    let diskstats = read_bounded(&paths.proc_path("diskstats")).unwrap_or_default();
    for device in block_devices(&diskstats) {
        let relative = format!("sys/block/{device}/stat");
        writer.put(&relative, &paths.sys_path(format!("block/{device}/stat")));
    }
    for index in 0..FD_FILES {
        writer.put_text(&format!("proc/self/fd/{index}"), "");
    }
    writer.put("sys/fs/cgroup/cgroup.controllers", &paths.cgroup_root().join("cgroup.controllers"));
    let own = read_bounded(&paths.proc_path("self/cgroup")).unwrap_or_default();
    let own_path = own
        .lines()
        .find_map(|line| line.strip_prefix("0::"))
        .unwrap_or("/")
        .trim_start_matches('/');
    writer.put_text("proc/self/cgroup", &format!("0::/{SCRUBBED_CGROUP}\n"));
    for file in CGROUP_FILES {
        let source = paths.cgroup_root().join(own_path).join(file);
        writer.put(&format!("sys/fs/cgroup/{SCRUBBED_CGROUP}/{file}"), &source);
    }
    let Captured { files, skipped } = Captured { files: writer.files, skipped: writer.skipped };
    let found = scan(&tree, &identity);
    if !found.is_empty() {
        let _ = fs::remove_dir_all(&tree);
        return Err(LabError::invalid(format!("the snapshot still leaks: {}", found.join("; "))));
    }
    let kernel = read_bounded(&tree.join("proc/sys/kernel/osrelease")).unwrap_or_default();
    let manifest = format!(
        "schema = 1\nname = \"{name}\"\nkernel = \"{}\"\nnote = \"{note}\"\nscrubbed = true\nfiles = {files}\n",
        kernel.trim()
    );
    let manifest_path = out.join("snapshot.toml");
    fs::write(&manifest_path, manifest).map_err(|error| LabError::io(&manifest_path, error))?;
    let expected: Expected = expectations(&tree)?;
    let expected_path = out.join("expected.toml");
    fs::write(&expected_path, toml::to_string(&expected)?)
        .map_err(|error| LabError::io(&expected_path, error))?;
    Ok(Captured { files, skipped })
}

pub fn scan(tree: &Path, identity: &Identity) -> Vec<String> {
    let mut found = Vec::new();
    let mut stack = vec![tree.to_path_buf()];
    while let Some(directory) = stack.pop() {
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Some(text) = read_bounded(&path) {
                for item in leaks(&text, identity) {
                    found.push(format!("{}: {item}", path.display()));
                }
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::filter_mounts;

    #[test]
    fn mounts_that_name_private_things_are_dropped() {
        let text = "/dev/sda1 / ext4 rw 0 0\n/dev/loop3 /snap/app/1 squashfs ro 0 0\n/dev/sdb1 /home/x ext4 rw 0 0\noverlay /var/lib/docker/overlay2/abc/merged overlay rw 0 0\ntmpfs /run tmpfs rw 0 0\ntmpfs /run/snapd/ns tmpfs rw 0 0\n";
        assert_eq!(filter_mounts(text), "/dev/sda1 / ext4 rw 0 0\ntmpfs /run tmpfs rw 0 0\n");
    }
}
