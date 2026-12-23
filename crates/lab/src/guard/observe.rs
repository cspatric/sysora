use std::fs;
use std::path::Path;

use sysora_host::HostPaths;

const CONTAINER_PREFIXES: [&str; 4] = ["docker-", "libpod-", "cri-containerd-", "crio-"];
const CONTAINER_PARENTS: [&str; 3] = ["system.slice", "machine.slice", "docker"];
const ORCHESTRATOR_PARENTS: [&str; 2] = ["kubepods.slice", "kubepods"];
const DIRECTORY_LIMIT: usize = 4096;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HostState {
    pub load_one: Option<f64>,
    pub cpus: usize,
    pub memory_total_kib: Option<u64>,
    pub memory_available_kib: Option<u64>,
    pub running_containers: usize,
    pub running_services: usize,
    pub public_listeners: usize,
}

fn read(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

fn populated(directory: &Path) -> bool {
    if let Some(events) = read(&directory.join("cgroup.events")) {
        return events.lines().any(|line| line.trim() == "populated 1");
    }
    read(&directory.join("cgroup.procs")).is_some_and(|procs| !procs.trim().is_empty())
}

fn directories(parent: &Path) -> Vec<(String, std::path::PathBuf)> {
    let Ok(entries) = fs::read_dir(parent) else {
        return Vec::new();
    };
    entries
        .flatten()
        .take(DIRECTORY_LIMIT)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| (entry.file_name().to_string_lossy().into_owned(), entry.path()))
        .collect()
}

fn is_container_scope(name: &str) -> bool {
    let trimmed = name.strip_suffix(".scope").unwrap_or(name);
    let identifier = CONTAINER_PREFIXES
        .iter()
        .find_map(|prefix| trimmed.strip_prefix(prefix))
        .unwrap_or(trimmed);
    identifier.len() >= 12 && identifier.chars().all(|c| c.is_ascii_hexdigit())
}

fn count_containers(root: &Path) -> usize {
    let mut found = 0;
    for parent in CONTAINER_PARENTS {
        found += directories(&root.join(parent))
            .iter()
            .filter(|(name, path)| is_container_scope(name) && populated(path))
            .count();
    }
    found + ORCHESTRATOR_PARENTS.iter().filter(|name| populated(&root.join(name))).count()
}

fn count_services(root: &Path) -> usize {
    directories(&root.join("system.slice"))
        .iter()
        .filter(|(name, path)| name.ends_with(".service") && populated(path))
        .count()
}

fn cpus_online(text: &str) -> usize {
    text.trim()
        .split(',')
        .map(|range| match range.split_once('-') {
            Some((low, high)) => match (low.parse::<usize>(), high.parse::<usize>()) {
                (Ok(low), Ok(high)) if high >= low => high - low + 1,
                _ => 0,
            },
            None => usize::from(range.parse::<usize>().is_ok()),
        })
        .sum()
}

fn is_loopback(address: &str) -> bool {
    address.ends_with("7F") && address.len() == 8 || address == "00000000000000000000000001000000"
}

fn public_listeners(paths: &HostPaths) -> usize {
    let mut ports = std::collections::BTreeSet::new();
    for table in ["net/tcp", "net/tcp6"] {
        let Some(text) = read(&paths.proc_path(table)) else {
            continue;
        };
        for line in text.lines().skip(1) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.get(3) != Some(&"0A") {
                continue;
            }
            if let Some((address, port)) = fields.get(1).and_then(|local| local.rsplit_once(':'))
                && !is_loopback(address)
            {
                ports.insert(port.to_owned());
            }
        }
    }
    ports.len()
}

fn meminfo(text: &str, key: &str) -> Option<u64> {
    text.lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))
        .and_then(|rest| rest.split_whitespace().next()?.parse().ok())
}

pub fn observe(paths: &HostPaths) -> HostState {
    let root = paths.cgroup_root();
    let load_one = read(&paths.proc_path("loadavg"))
        .and_then(|text| text.split_whitespace().next()?.parse().ok());
    let memory = read(&paths.proc_path("meminfo")).unwrap_or_default();
    HostState {
        load_one,
        cpus: read(&paths.sys_path("devices/system/cpu/online"))
            .map_or(0, |text| cpus_online(&text)),
        memory_total_kib: meminfo(&memory, "MemTotal"),
        memory_available_kib: meminfo(&memory, "MemAvailable"),
        running_containers: count_containers(&root),
        running_services: count_services(&root),
        public_listeners: public_listeners(paths),
    }
}
