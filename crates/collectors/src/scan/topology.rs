use std::collections::{BTreeMap, HashMap};

use sysora_graph::{
    Completeness, DescriptorReport, DescriptorScan, DeviceNumber, FileKey, FileRecord, FileScan,
    MountScan, ProcessKey, Protocol, Scan, SocketKey, SocketRecord, SocketScan, SocketTable,
    Unavailable,
};

use super::gate::Gate;
use super::mounts::{MountIndex, parse_mountinfo};
use super::reader::{bracketed_id, device_numbers};
use super::scanner::{PassStats, clamp32};
use super::settings::ProcessSettings;
use super::sockets::parse_table;
use super::table::Tracked;
use crate::CollectContext;

const SOCKET_NAMESPACES_PER_PASS: usize = 4;
const MOUNT_NAMESPACES_PER_PASS: usize = 2;
const MOUNT_REFRESH_PASSES: u64 = 10;
const SOCKET_LINE_BYTES: usize = 160;
const MOUNTINFO_BYTES: usize = 262_144;
const MAX_MOUNTS: usize = 512;
const TABLES: [(&str, Protocol); 4] = [
    ("tcp", Protocol::Tcp),
    ("tcp6", Protocol::Tcp),
    ("udp", Protocol::Udp),
    ("udp6", Protocol::Udp),
];

pub(crate) struct Io<'a, 'c> {
    pub(crate) context: &'a CollectContext<'c>,
    pub(crate) gate: &'a mut Gate,
    pub(crate) stats: &'a mut PassStats,
    pub(crate) scans: &'a mut Vec<Scan>,
}

#[derive(Debug, Default)]
pub(crate) struct Topology {
    mounts: HashMap<u64, MountIndex>,
    sockets_read: HashMap<u64, u64>,
    mounts_read: HashMap<u64, u64>,
    files: HashMap<String, FileKey>,
    cursor: u32,
}

fn representatives(
    tracked: &HashMap<u32, Tracked>,
    select: impl Fn(&Tracked) -> Option<u64>,
) -> BTreeMap<u64, String> {
    let mut lowest: BTreeMap<u64, u32> = BTreeMap::new();
    for (pid, entry) in tracked {
        if let Some(namespace) = select(entry) {
            lowest.entry(namespace).and_modify(|found| *found = (*found).min(*pid)).or_insert(*pid);
        }
    }
    lowest.into_iter().map(|(namespace, pid)| (namespace, pid.to_string())).collect()
}

fn own_namespace(context: &CollectContext<'_>, gate: &mut Gate, kind: &str) -> Option<u64> {
    let path = context.paths.proc_path(format!("self/ns/{kind}"));
    gate.link(&path)?.ok().and_then(|text| bracketed_id(&text, kind))
}

fn failure(denied: usize, absent: usize) -> Unavailable {
    if denied > 0 {
        Unavailable::Denied
    } else if absent > 0 {
        Unavailable::Absent
    } else {
        Unavailable::Failed
    }
}

impl Topology {
    pub(crate) fn forget(&mut self, tracked: &HashMap<u32, Tracked>) {
        let nets: std::collections::HashSet<u64> =
            tracked.values().filter_map(|entry| entry.net).collect();
        let mnts: std::collections::HashSet<u64> =
            tracked.values().filter_map(|entry| entry.mnt).collect();
        self.sockets_read.retain(|namespace, _| nets.contains(namespace));
        self.mounts_read.retain(|namespace, _| mnts.contains(namespace));
        self.mounts.retain(|namespace, _| mnts.contains(namespace));
    }

    pub(crate) fn run(
        &mut self,
        settings: &ProcessSettings,
        tracked: &HashMap<u32, Tracked>,
        pids: &[u32],
        io: &mut Io<'_, '_>,
    ) {
        if settings.mounts {
            self.read_mounts(tracked, io);
        }
        if !settings.files.is_empty() {
            self.read_files(settings, io);
        }
        if settings.sockets {
            self.read_sockets(settings, tracked, io);
        }
        if settings.descriptors > 0 {
            self.walk_descriptors(settings, tracked, pids, io);
        }
    }

    fn read_mounts(&mut self, tracked: &HashMap<u32, Tracked>, io: &mut Io<'_, '_>) {
        let pass = io.stats.pass;
        let mut found = representatives(tracked, |entry| entry.mnt);
        if let Some(own) = own_namespace(io.context, io.gate, "mnt") {
            found.entry(own).or_insert_with(|| "self".to_owned());
        }
        let mut due: Vec<u64> = found
            .keys()
            .copied()
            .filter(|namespace| {
                self.mounts_read
                    .get(namespace)
                    .is_none_or(|last| pass.saturating_sub(*last) >= MOUNT_REFRESH_PASSES)
            })
            .collect();
        due.sort_by_key(|namespace| {
            (self.mounts_read.get(namespace).copied().unwrap_or(0), *namespace)
        });
        for namespace in due.into_iter().take(MOUNT_NAMESPACES_PER_PASS) {
            let Some(representative) = found.get(&namespace) else { continue };
            let path = io.context.paths.proc_path(format!("{representative}/mountinfo"));
            let Some(outcome) = io.gate.table(&path, MOUNTINFO_BYTES) else { return };
            self.mounts_read.insert(namespace, pass);
            let scan = match outcome {
                Ok(bounded) => {
                    let parsed = parse_mountinfo(&bounded.text, namespace, MAX_MOUNTS);
                    self.mounts.insert(namespace, MountIndex::new(&parsed.mounts));
                    let completeness = if bounded.truncated || parsed.truncated {
                        Completeness::Capped { examined: clamp32(parsed.mounts.len()) }
                    } else {
                        Completeness::Complete
                    };
                    MountScan { at: io.context.at, namespace, completeness, mounts: parsed.mounts }
                }
                Err(why) => MountScan {
                    at: io.context.at,
                    namespace,
                    completeness: Completeness::Unavailable { reason: why },
                    mounts: Vec::new(),
                },
            };
            io.scans.push(Scan::Mounts(scan));
        }
    }

    fn read_files(&mut self, settings: &ProcessSettings, io: &mut Io<'_, '_>) {
        let mut records = Vec::new();
        let mut complete = true;
        for path in &settings.files {
            match io.gate.identity(&io.context.paths.host_path(path)) {
                None => {
                    complete = false;
                    break;
                }
                Some(Ok((device, inode))) => {
                    let (major, minor) = device_numbers(device);
                    let key = FileKey { device: DeviceNumber::new(major, minor), inode };
                    self.files.insert(path.clone(), key);
                    records.push(FileRecord { key, path: path.clone() });
                }
                Some(Err(Unavailable::Absent)) => {
                    self.files.remove(path);
                }
                Some(Err(_)) => complete = false,
            }
        }
        let completeness = if complete {
            Completeness::Complete
        } else {
            Completeness::partial(clamp32(records.len()), clamp32(settings.files.len()))
        };
        io.scans.push(Scan::Files(FileScan { at: io.context.at, completeness, files: records }));
    }

    fn read_sockets(
        &mut self,
        settings: &ProcessSettings,
        tracked: &HashMap<u32, Tracked>,
        io: &mut Io<'_, '_>,
    ) {
        let pass = io.stats.pass;
        let mut found = representatives(tracked, |entry| entry.net);
        if let Some(own) = own_namespace(io.context, io.gate, "net") {
            found.entry(own).or_insert_with(|| "self".to_owned());
        }
        let mut order: Vec<u64> = found.keys().copied().collect();
        order.sort_by_key(|namespace| {
            (self.sockets_read.get(namespace).copied().unwrap_or(0), *namespace)
        });
        let mut tables = Vec::new();
        for namespace in order.into_iter().take(SOCKET_NAMESPACES_PER_PASS) {
            let Some(representative) = found.get(&namespace) else { continue };
            if !io.gate.is_open() {
                break;
            }
            let table = read_socket_table(settings, namespace, representative, io);
            match table.completeness {
                Completeness::Unavailable { reason } => io.stats.sockets.miss(reason),
                _ => io.stats.sockets.ok += 1,
            }
            self.sockets_read.insert(namespace, pass);
            tables.push(table);
        }
        if !tables.is_empty() {
            io.scans.push(Scan::Sockets(SocketScan { at: io.context.at, tables }));
        }
    }

    fn walk_descriptors(
        &mut self,
        settings: &ProcessSettings,
        tracked: &HashMap<u32, Tracked>,
        pids: &[u32],
        io: &mut Io<'_, '_>,
    ) {
        let start = pids.partition_point(|pid| *pid <= self.cursor);
        let mut reports = Vec::new();
        let mut attempts = 0;
        let mut last = None;
        for pid in pids[start..].iter().chain(&pids[..start]) {
            if attempts >= settings.descriptors || !io.gate.is_open() {
                break;
            }
            let Some(entry) = tracked.get(pid) else { continue };
            attempts += 1;
            last = Some(*pid);
            match self.walk(*pid, entry, settings, io) {
                Walk::Report(report) => {
                    io.stats.descriptors.ok += 1;
                    reports.push(report);
                }
                Walk::Missed(why) => io.stats.descriptors.miss(why),
                Walk::Closed => break,
            }
        }
        if let Some(last) = last {
            self.cursor = last;
        }
        let completeness = Completeness::partial(clamp32(reports.len()), clamp32(pids.len()));
        io.scans.push(Scan::Descriptors(DescriptorScan {
            at: io.context.at,
            completeness,
            reports,
        }));
    }

    fn walk(
        &self,
        pid: u32,
        entry: &Tracked,
        settings: &ProcessSettings,
        io: &mut Io<'_, '_>,
    ) -> Walk {
        let directory = io.context.paths.proc_path(format!("{pid}/fd"));
        let names = match io.gate.names(&directory, settings.max_descriptors) {
            None => return Walk::Closed,
            Some(Err(why)) => return Walk::Missed(why),
            Some(Ok(names)) => names,
        };
        let index = entry.mnt.and_then(|namespace| self.mounts.get(&namespace));
        let mut report = DescriptorReport {
            process: ProcessKey::new(pid, entry.start),
            sockets: Vec::new(),
            mounts: Vec::new(),
            files: Vec::new(),
            complete: !names.truncated,
        };
        for name in &names.names {
            let target = match io.gate.link(&directory.join(name)) {
                None => {
                    report.complete = false;
                    break;
                }
                Some(Err(Unavailable::Absent)) => continue,
                Some(Err(_)) => {
                    report.complete = false;
                    continue;
                }
                Some(Ok(target)) => target,
            };
            self.classify(&target, entry, index, &mut report);
        }
        report.sockets.sort_unstable();
        report.sockets.dedup();
        report.mounts.sort_unstable();
        report.mounts.dedup();
        report.files.sort_unstable();
        report.files.dedup();
        Walk::Report(report)
    }

    fn classify(
        &self,
        target: &str,
        entry: &Tracked,
        index: Option<&MountIndex>,
        report: &mut DescriptorReport,
    ) {
        if let Some(inode) = bracketed_id(target, "socket") {
            match entry.net {
                Some(netns) => report.sockets.push(SocketKey::new(netns, inode)),
                None => report.complete = false,
            }
            return;
        }
        if !target.starts_with('/') {
            return;
        }
        let path = target.strip_suffix(" (deleted)").unwrap_or(target);
        if let Some(key) = self.files.get(path) {
            report.files.push(*key);
        }
        match index.and_then(|index| index.holding(path)) {
            Some(mount) => report.mounts.push(mount),
            None => report.complete = false,
        }
    }
}

enum Walk {
    Report(DescriptorReport),
    Missed(Unavailable),
    Closed,
}

fn read_socket_table(
    settings: &ProcessSettings,
    namespace: u64,
    representative: &str,
    io: &mut Io<'_, '_>,
) -> SocketTable {
    let limit = settings.max_sockets.saturating_mul(SOCKET_LINE_BYTES);
    let mut sockets: Vec<SocketRecord> = Vec::new();
    let (mut readable, mut denied, mut absent, mut capped, mut closed) = (0, 0, 0, false, false);
    for (file, protocol) in TABLES {
        let path = io.context.paths.proc_path(format!("{representative}/net/{file}"));
        match io.gate.table(&path, limit) {
            None => {
                closed = true;
                break;
            }
            Some(Err(Unavailable::Denied)) => denied += 1,
            Some(Err(Unavailable::Absent)) => absent += 1,
            Some(Err(Unavailable::Failed)) => {}
            Some(Ok(bounded)) => {
                readable += 1;
                let room = settings.max_sockets.saturating_sub(sockets.len());
                let parsed = parse_table(&bounded.text, namespace, protocol, room);
                capped |= bounded.truncated || parsed.truncated;
                sockets.extend(parsed.records);
            }
        }
    }
    let completeness = if readable == 0 {
        Completeness::Unavailable { reason: failure(denied, absent) }
    } else if capped {
        Completeness::Capped { examined: clamp32(sockets.len()) }
    } else if denied > 0 || closed {
        Completeness::partial(clamp32(readable + absent), clamp32(TABLES.len()))
    } else {
        Completeness::Complete
    };
    SocketTable { netns: namespace, completeness, sockets }
}
