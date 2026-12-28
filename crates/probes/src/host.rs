use std::path::PathBuf;

use serde::Serialize;

use crate::fs::HostFs;
use crate::process::{kib, pairs};
use crate::runner::{CgroupRef, Top, clean};
use crate::spec::{CostClass, Meter, Probe, ProbeSpec, Reading, RiskClass};

pub(crate) const SCAN_PID_CAP: usize = 4_096;
pub(crate) const SCAN_READ_CAP: usize = 4_096;
pub(crate) const LOG_BYTES: usize = 8_192;
pub(crate) const LOG_LINES: usize = 20;

#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq)]
pub struct Stall {
    pub some_avg10: Option<f64>,
    pub full_avg10: Option<f64>,
}

fn stall(text: &str) -> Stall {
    let mut out = Stall::default();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let kind = fields.next();
        let avg = fields.find_map(|f| f.strip_prefix("avg10=")).and_then(|v| v.parse::<f64>().ok());
        match kind {
            Some("some") => out.some_avg10 = avg,
            Some("full") => out.full_avg10 = avg,
            _ => {}
        }
    }
    out
}

fn number(text: &str) -> Option<u64> {
    text.trim().parse().ok()
}

fn maximum(text: &str) -> Option<u64> {
    let text = text.trim();
    if text == "max" { None } else { text.parse().ok() }
}

#[derive(Debug, Serialize, PartialEq)]
pub struct CgroupStats {
    pub memory_current: Option<u64>,
    pub memory_max: Option<u64>,
    pub memory_oom_kills: Option<u64>,
    pub memory_max_events: Option<u64>,
    pub memory_high_events: Option<u64>,
    pub pids_current: Option<u64>,
    pub pids_max: Option<u64>,
    pub cpu_throttled_periods: Option<u64>,
    pub cpu_periods: Option<u64>,
    pub memory_pressure: Stall,
    pub cpu_pressure: Stall,
    pub io_pressure: Stall,
    pub io_read_bytes: Option<u64>,
    pub io_write_bytes: Option<u64>,
}

pub(crate) struct Cgroup;

impl Probe for Cgroup {
    type Input = CgroupRef;
    type Output = CgroupStats;

    fn spec(&self) -> ProbeSpec {
        ProbeSpec::new("cgroup_stats", CostClass::C1, RiskClass::ReadOnly)
    }

    fn read(&self, fs: &HostFs, target: &CgroupRef, _: &Meter) -> Reading<CgroupStats> {
        let directory = fs.paths().cgroup_root().join(target.path());
        let label = format!("cgroup:{}", target.path());
        if let Err(why) = fs.stat(&directory) {
            return Reading::unavailable(why, &label);
        }
        let file = |name: &str| fs.read_file(&directory.join(name), 8_192).ok().map(|t| t.text);
        let mut stats = CgroupStats {
            memory_current: file("memory.current").as_deref().and_then(number),
            memory_max: file("memory.max").as_deref().and_then(maximum),
            memory_oom_kills: None,
            memory_max_events: None,
            memory_high_events: None,
            pids_current: file("pids.current").as_deref().and_then(number),
            pids_max: file("pids.max").as_deref().and_then(maximum),
            cpu_throttled_periods: None,
            cpu_periods: None,
            memory_pressure: file("memory.pressure").as_deref().map(stall).unwrap_or_default(),
            cpu_pressure: file("cpu.pressure").as_deref().map(stall).unwrap_or_default(),
            io_pressure: file("io.pressure").as_deref().map(stall).unwrap_or_default(),
            io_read_bytes: None,
            io_write_bytes: None,
        };
        for line in file("memory.events").unwrap_or_default().lines() {
            let mut fields = line.split_whitespace();
            let (Some(key), Some(value)) =
                (fields.next(), fields.next().and_then(|v| v.parse().ok()))
            else {
                continue;
            };
            match key {
                "oom_kill" => stats.memory_oom_kills = Some(value),
                "max" => stats.memory_max_events = Some(value),
                "high" => stats.memory_high_events = Some(value),
                _ => {}
            }
        }
        for line in file("cpu.stat").unwrap_or_default().lines() {
            let mut fields = line.split_whitespace();
            let (Some(key), Some(value)) =
                (fields.next(), fields.next().and_then(|v| v.parse().ok()))
            else {
                continue;
            };
            match key {
                "nr_throttled" => stats.cpu_throttled_periods = Some(value),
                "nr_periods" => stats.cpu_periods = Some(value),
                _ => {}
            }
        }
        for line in file("io.stat").unwrap_or_default().lines().take(16) {
            for field in line.split_whitespace().skip(1) {
                let Some((key, value)) = field.split_once('=') else { continue };
                let Ok(value) = value.parse::<u64>() else { continue };
                match key {
                    "rbytes" => {
                        stats.io_read_bytes =
                            Some(stats.io_read_bytes.unwrap_or(0).saturating_add(value));
                    }
                    "wbytes" => {
                        stats.io_write_bytes =
                            Some(stats.io_write_bytes.unwrap_or(0).saturating_add(value));
                    }
                    _ => {}
                }
            }
        }
        Reading::observed(stats, vec![label])
    }
}

#[derive(Debug, Serialize, PartialEq)]
pub struct HostPressure {
    pub cpu: Stall,
    pub memory: Stall,
    pub io: Stall,
}

pub(crate) struct Pressure;

impl Probe for Pressure {
    type Input = ();
    type Output = HostPressure;

    fn spec(&self) -> ProbeSpec {
        ProbeSpec::new("host_pressure", CostClass::C0, RiskClass::ReadOnly)
    }

    fn read(&self, fs: &HostFs, (): &(), _: &Meter) -> Reading<HostPressure> {
        let mut sources = Vec::new();
        let mut read = |name: &str| {
            let path = format!("pressure/{name}");
            sources.push(format!("/proc/{path}"));
            fs.read_file(&fs.proc(&path), 1_024)
        };
        let (cpu, memory, io) = (read("cpu"), read("memory"), read("io"));
        match (cpu, memory, io) {
            (Ok(cpu), Ok(memory), Ok(io)) => Reading::observed(
                HostPressure {
                    cpu: stall(&cpu.text),
                    memory: stall(&memory.text),
                    io: stall(&io.text),
                },
                sources,
            ),
            (Err(why), _, _) | (_, Err(why), _) | (_, _, Err(why)) => {
                Reading::unavailable(why, "/proc/pressure")
            }
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct HostMemory {
    #[serde(rename = "total_bytes")]
    pub total: Option<u64>,
    pub available_bytes: Option<u64>,
    pub swap_total_bytes: Option<u64>,
    pub swap_free_bytes: Option<u64>,
}

pub(crate) struct Memory;

impl Probe for Memory {
    type Input = ();
    type Output = HostMemory;

    fn spec(&self) -> ProbeSpec {
        ProbeSpec::new("host_memory", CostClass::C0, RiskClass::ReadOnly)
    }

    fn read(&self, fs: &HostFs, (): &(), _: &Meter) -> Reading<HostMemory> {
        let text = match fs.read_file(&fs.proc("meminfo"), 8_192) {
            Ok(text) => text,
            Err(why) => return Reading::unavailable(why, "/proc/meminfo"),
        };
        let mut memory = HostMemory {
            total: None,
            available_bytes: None,
            swap_total_bytes: None,
            swap_free_bytes: None,
        };
        for (key, value) in pairs(&text.text) {
            match key {
                "MemTotal" => memory.total = kib(value),
                "MemAvailable" => memory.available_bytes = kib(value),
                "SwapTotal" => memory.swap_total_bytes = kib(value),
                "SwapFree" => memory.swap_free_bytes = kib(value),
                _ => {}
            }
        }
        Reading::observed(memory, vec!["/proc/meminfo".to_owned()])
    }
}

#[derive(Debug, Serialize, PartialEq)]
pub struct HostLimits {
    pub load_1m: Option<f64>,
    pub runnable: Option<u64>,
    pub tasks: Option<u64>,
    pub cpus: Option<u64>,
    pub file_handles_used: Option<u64>,
    pub file_handles_max: Option<u64>,
    pub conntrack_count: Option<u64>,
    pub conntrack_max: Option<u64>,
    pub pid_max: Option<u64>,
}

pub(crate) struct Limits;

fn cpu_count(text: &str) -> Option<u64> {
    let mut total = 0;
    for part in text.trim().split(',') {
        match part.split_once('-') {
            Some((low, high)) => {
                total += high.parse::<u64>().ok()?.checked_sub(low.parse::<u64>().ok()?)? + 1;
            }
            None => total += part.parse::<u64>().map(|_| 1).ok()?,
        }
    }
    Some(total)
}

impl Probe for Limits {
    type Input = ();
    type Output = HostLimits;

    fn spec(&self) -> ProbeSpec {
        ProbeSpec::new("host_limits", CostClass::C0, RiskClass::ReadOnly)
    }

    fn read(&self, fs: &HostFs, (): &(), _: &Meter) -> Reading<HostLimits> {
        let text = |path: PathBuf| fs.read_file(&path, 1_024).ok().map(|t| t.text);
        let load = text(fs.proc("loadavg"));
        let Some(load) = load else {
            return Reading::unavailable(sysora_graph::Unavailable::Absent, "/proc/loadavg");
        };
        let fields: Vec<&str> = load.split_whitespace().collect();
        let (runnable, tasks) = fields
            .get(3)
            .and_then(|f| f.split_once('/'))
            .map_or((None, None), |(r, t)| (number(r), number(t)));
        let handles = text(fs.proc("sys/fs/file-nr"));
        let handle_fields: Vec<&str> =
            handles.as_deref().unwrap_or("").split_whitespace().collect();
        let limits = HostLimits {
            load_1m: fields.first().and_then(|f| f.parse().ok()),
            runnable,
            tasks,
            cpus: text(fs.paths().sys_path("devices/system/cpu/online"))
                .as_deref()
                .and_then(cpu_count),
            file_handles_used: handle_fields.first().and_then(|f| f.parse().ok()),
            file_handles_max: handle_fields.get(2).and_then(|f| f.parse().ok()),
            conntrack_count: text(fs.proc("sys/net/netfilter/nf_conntrack_count"))
                .as_deref()
                .and_then(number),
            conntrack_max: text(fs.proc("sys/net/netfilter/nf_conntrack_max"))
                .as_deref()
                .and_then(number),
            pid_max: text(fs.proc("sys/kernel/pid_max")).as_deref().and_then(number),
        };
        Reading::observed(limits, vec!["/proc/loadavg".to_owned(), "/proc/sys".to_owned()])
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct DiskActivity {
    pub devices: Vec<DeviceActivity>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct DeviceActivity {
    pub device: String,
    pub in_flight: u64,
    pub io_ticks_ms: u64,
}

pub(crate) struct Disks;

impl Probe for Disks {
    type Input = ();
    type Output = DiskActivity;

    fn spec(&self) -> ProbeSpec {
        ProbeSpec::new("disk_activity", CostClass::C0, RiskClass::ReadOnly)
    }

    fn read(&self, fs: &HostFs, (): &(), _: &Meter) -> Reading<DiskActivity> {
        let text = match fs.read_file(&fs.proc("diskstats"), 65_536) {
            Ok(text) => text,
            Err(why) => return Reading::unavailable(why, "/proc/diskstats"),
        };
        let mut devices = Vec::new();
        for line in text.text.lines() {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let (Some(name), Some(flight), Some(ticks)) =
                (fields.get(2), fields.get(11), fields.get(12))
            else {
                continue;
            };
            if name.starts_with("loop") || name.starts_with("ram") {
                continue;
            }
            let (Ok(in_flight), Ok(io_ticks_ms)) = (flight.parse(), ticks.parse()) else {
                continue;
            };
            devices.push(DeviceActivity { device: clean(name, 32), in_flight, io_ticks_ms });
        }
        let cut = devices.len() > 32;
        devices.truncate(32);
        let value = DiskActivity { devices };
        if cut {
            Reading::partial(
                value,
                vec!["/proc/diskstats".to_owned()],
                "only the first 32 devices are listed",
            )
        } else {
            Reading::observed(value, vec!["/proc/diskstats".to_owned()])
        }
    }
}

#[derive(Debug, Serialize, PartialEq)]
pub struct FilesystemUse {
    pub used_percent: Option<f64>,
    pub inodes_used_percent: Option<f64>,
    pub available_bytes: u64,
}

pub(crate) struct Filesystem;

fn percent_used(total: u64, available: u64) -> Option<f64> {
    (total > 0).then(|| {
        sysora_telemetry::lossy_f64(total.saturating_sub(available))
            / sysora_telemetry::lossy_f64(total)
            * 100.0
    })
}

impl Probe for Filesystem {
    type Input = String;
    type Output = FilesystemUse;

    fn spec(&self) -> ProbeSpec {
        ProbeSpec::new("filesystem", CostClass::C1, RiskClass::ReadOnly)
    }

    fn read(&self, fs: &HostFs, mount: &String, _: &Meter) -> Reading<FilesystemUse> {
        let label = format!("statvfs:{mount}");
        let path = fs.paths().host_path(mount);
        match fs.usage(&path) {
            Ok(usage) => Reading::observed(
                FilesystemUse {
                    used_percent: percent_used(usage.total_bytes, usage.available_bytes),
                    inodes_used_percent: percent_used(usage.total_inodes, usage.available_inodes),
                    available_bytes: usage.available_bytes,
                },
                vec![label],
            ),
            Err(why) => Reading::unavailable(why, &label),
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct SocketOwners {
    pub owners: Vec<u32>,
}

pub(crate) struct Owners;

impl Probe for Owners {
    type Input = u64;
    type Output = SocketOwners;

    fn spec(&self) -> ProbeSpec {
        ProbeSpec::new("socket_owners", CostClass::C3, RiskClass::ReadOnlySensitive)
    }

    fn read(&self, fs: &HostFs, inode: &u64, meter: &Meter) -> Reading<SocketOwners> {
        let wanted = format!("socket:[{inode}]");
        let pids = match fs.list_directory(fs.paths().proc(), SCAN_PID_CAP * 4) {
            Ok(names) => names,
            Err(why) => return Reading::unavailable(why, "/proc"),
        };
        let mut owners = Vec::new();
        let mut cut = pids.truncated;
        let mut reads = 0;
        'pids: for pid in pids.names.iter().filter_map(|n| n.parse::<u32>().ok()).take(SCAN_PID_CAP)
        {
            let directory = fs.proc(&format!("{pid}/fd"));
            let Ok(names) = fs.list_directory(&directory, 256) else { continue };
            for entry in names.names {
                if reads >= SCAN_READ_CAP || meter.expired() {
                    cut = true;
                    break 'pids;
                }
                reads += 1;
                if fs.read_link(&directory.join(entry)).is_ok_and(|link| link == wanted) {
                    owners.push(pid);
                    break;
                }
            }
        }
        let value = SocketOwners { owners };
        if cut {
            Reading::partial(
                value,
                vec!["/proc/<pid>/fd".to_owned()],
                "the search stopped at its bounds",
            )
        } else {
            Reading::observed(value, vec!["/proc/<pid>/fd".to_owned()])
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct TopEntry {
    pub pid: u32,
    pub start: u64,
    pub name: String,
    pub value: u64,
}

pub(crate) struct TopEntities;

impl Probe for TopEntities {
    type Input = Top;
    type Output = Vec<TopEntry>;

    fn spec(&self) -> ProbeSpec {
        ProbeSpec::new("top_entities", CostClass::C2, RiskClass::ReadOnly)
    }

    fn read(&self, fs: &HostFs, top: &Top, meter: &Meter) -> Reading<Vec<TopEntry>> {
        let pids = match fs.list_directory(fs.paths().proc(), SCAN_PID_CAP * 4) {
            Ok(names) => names,
            Err(why) => return Reading::unavailable(why, "/proc"),
        };
        let mut entries = Vec::new();
        let mut cut = pids.truncated;
        for pid in pids.names.iter().filter_map(|n| n.parse::<u32>().ok()) {
            if entries.len() >= SCAN_READ_CAP || meter.expired() {
                cut = true;
                break;
            }
            let Ok(text) = fs.read_file(&fs.proc(&format!("{pid}/stat")), 4_096) else { continue };
            let Some(parsed) = parse_stat(&text.text) else { continue };
            let value = match top.family {
                crate::runner::Family::Cpu => parsed.cpu_ticks,
                crate::runner::Family::Memory => parsed.rss_pages,
                crate::runner::Family::Threads => parsed.threads,
            };
            entries.push(TopEntry { pid, start: parsed.start, name: parsed.name, value });
        }
        entries.sort_by(|a, b| b.value.cmp(&a.value).then(a.pid.cmp(&b.pid)));
        entries.truncate(top.limit.clamp(1, 32));
        if cut {
            Reading::partial(
                entries,
                vec!["/proc/<pid>/stat".to_owned()],
                "the scan stopped at its bounds",
            )
        } else {
            Reading::observed(entries, vec!["/proc/<pid>/stat".to_owned()])
        }
    }
}

struct ParsedStat {
    name: String,
    cpu_ticks: u64,
    rss_pages: u64,
    threads: u64,
    start: u64,
}

fn parse_stat(text: &str) -> Option<ParsedStat> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    let rest: Vec<&str> = text.get(close + 1..)?.split_whitespace().collect();
    let field = |index: usize| rest.get(index)?.parse::<u64>().ok();
    Some(ParsedStat {
        name: clean(text.get(open + 1..close)?, 32),
        cpu_ticks: field(11)?.saturating_add(field(12)?),
        threads: field(17)?,
        start: field(19)?,
        rss_pages: field(21)?,
    })
}

pub(crate) fn start_time(text: &str) -> Option<u64> {
    parse_stat(text).map(|parsed| parsed.start)
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct LogLines {
    pub lines: Vec<String>,
}

pub(crate) struct LogTail {
    pub(crate) sources: Vec<PathBuf>,
}

impl Probe for LogTail {
    type Input = usize;
    type Output = LogLines;

    fn spec(&self) -> ProbeSpec {
        ProbeSpec::new("log_tail", CostClass::C1, RiskClass::ReadOnlySensitive)
    }

    fn read(&self, fs: &HostFs, index: &usize, _: &Meter) -> Reading<LogLines> {
        let Some(path) = self.sources.get(*index) else {
            return Reading::unavailable(sysora_graph::Unavailable::Absent, "log source");
        };
        let label = format!("log:{}", path.display());
        match fs.read_tail(&fs.paths().host_path(path), LOG_BYTES) {
            Ok(text) => {
                let mut lines: Vec<String> =
                    text.text.lines().map(|line| clean(line, 256)).collect();
                if text.truncated && !lines.is_empty() {
                    lines.remove(0);
                }
                let skip = lines.len().saturating_sub(LOG_LINES);
                let lines: Vec<String> = lines.into_iter().skip(skip).collect();
                let value = LogLines { lines };
                if text.truncated {
                    Reading::partial(value, vec![label], "only the end of the file was read")
                } else {
                    Reading::observed(value, vec![label])
                }
            }
            Err(why) => Reading::unavailable(why, &label),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{cpu_count, parse_stat, stall};

    #[test]
    fn cpu_lists_are_counted() {
        assert_eq!(cpu_count("0-3\n"), Some(4));
        assert_eq!(cpu_count("0,2-3"), Some(3));
        assert_eq!(cpu_count("x"), None);
    }

    #[test]
    fn stat_fields_are_read_after_the_last_parenthesis() {
        let line = "42 (a) b)) S 1 42 42 0 -1 0 0 0 0 0 7 3 0 0 20 0 5 0 900 0 77 0\n";
        let parsed = parse_stat(line).unwrap();
        assert_eq!(
            (parsed.cpu_ticks, parsed.threads, parsed.start, parsed.rss_pages),
            (10, 5, 900, 77)
        );
        assert_eq!(parsed.name, "a) b)");
    }

    #[test]
    fn pressure_lines_give_the_ten_second_average() {
        let value = stall(
            "some avg10=1.50 avg60=0 avg300=0 total=1\nfull avg10=0.25 avg60=0 avg300=0 total=1\n",
        );
        assert_eq!((value.some_avg10, value.full_avg10), (Some(1.5), Some(0.25)));
    }
}
