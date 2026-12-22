use std::collections::BTreeMap;

use serde::Serialize;

use crate::fs::HostFs;
use crate::runner::ProcessRef;
use crate::spec::{CostClass, Meter, Probe, ProbeSpec, Reading, RiskClass};

pub(crate) const FD_LISTING_CAP: usize = 4_096;
pub(crate) const FD_LINK_CAP: usize = 512;
pub(crate) const STACK_LINES: usize = 32;

pub(crate) fn pairs(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines()
        .filter_map(|line| line.split_once(':'))
        .map(|(key, value)| (key.trim(), value.trim()))
}

pub(crate) fn kib(value: &str) -> Option<u64> {
    value.split_whitespace().next()?.parse::<u64>().ok().map(|n| n.saturating_mul(1_024))
}

fn source(target: ProcessRef, file: &str) -> String {
    format!("/proc/{}/{file}", target.pid)
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct StatusInfo {
    pub name: String,
    pub state: String,
    pub threads: Option<u64>,
    pub rss_bytes: Option<u64>,
    pub swap_bytes: Option<u64>,
    pub voluntary_switches: Option<u64>,
    pub involuntary_switches: Option<u64>,
}

pub(crate) struct Status;

impl Probe for Status {
    type Input = ProcessRef;
    type Output = StatusInfo;

    fn spec(&self) -> ProbeSpec {
        ProbeSpec::new("status", CostClass::C0, RiskClass::ReadOnly)
    }

    fn read(&self, fs: &HostFs, target: &ProcessRef, _: &Meter) -> Reading<StatusInfo> {
        let name = source(*target, "status");
        let text = match fs.read_file(&fs.proc(&format!("{}/status", target.pid)), 16_384) {
            Ok(text) => text,
            Err(why) => return Reading::unavailable(why, &name),
        };
        let mut info = StatusInfo {
            name: String::new(),
            state: String::new(),
            threads: None,
            rss_bytes: None,
            swap_bytes: None,
            voluntary_switches: None,
            involuntary_switches: None,
        };
        for (key, value) in pairs(&text.text) {
            match key {
                "Name" => info.name = crate::runner::clean(value, 32),
                "State" => info.state = crate::runner::clean(value, 16),
                "Threads" => info.threads = value.parse().ok(),
                "VmRSS" => info.rss_bytes = kib(value),
                "VmSwap" => info.swap_bytes = kib(value),
                "voluntary_ctxt_switches" => info.voluntary_switches = value.parse().ok(),
                "nonvoluntary_ctxt_switches" => info.involuntary_switches = value.parse().ok(),
                _ => {}
            }
        }
        Reading::observed(info, vec![name])
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct IoInfo {
    pub read_bytes: Option<u64>,
    pub write_bytes: Option<u64>,
    pub read_chars: Option<u64>,
    pub write_chars: Option<u64>,
}

pub(crate) struct Io;

impl Probe for Io {
    type Input = ProcessRef;
    type Output = IoInfo;

    fn spec(&self) -> ProbeSpec {
        ProbeSpec::new("io", CostClass::C0, RiskClass::ReadOnly)
    }

    fn read(&self, fs: &HostFs, target: &ProcessRef, _: &Meter) -> Reading<IoInfo> {
        let name = source(*target, "io");
        let text = match fs.read_file(&fs.proc(&format!("{}/io", target.pid)), 4_096) {
            Ok(text) => text,
            Err(why) => return Reading::unavailable(why, &name),
        };
        let mut info =
            IoInfo { read_bytes: None, write_bytes: None, read_chars: None, write_chars: None };
        for (key, value) in pairs(&text.text) {
            let number = value.parse().ok();
            match key {
                "read_bytes" => info.read_bytes = number,
                "write_bytes" => info.write_bytes = number,
                "rchar" => info.read_chars = number,
                "wchar" => info.write_chars = number,
                _ => {}
            }
        }
        Reading::observed(info, vec![name])
    }
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Limit {
    Unlimited,
    Value(u64),
}

fn limit(text: &str) -> Option<Limit> {
    if text == "unlimited" { Some(Limit::Unlimited) } else { text.parse().ok().map(Limit::Value) }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct LimitsInfo {
    pub open_files_soft: Option<Limit>,
    pub open_files_hard: Option<Limit>,
    pub processes_soft: Option<Limit>,
    pub processes_hard: Option<Limit>,
}

pub(crate) struct Limits;

impl Probe for Limits {
    type Input = ProcessRef;
    type Output = LimitsInfo;

    fn spec(&self) -> ProbeSpec {
        ProbeSpec::new("limits", CostClass::C0, RiskClass::ReadOnly)
    }

    fn read(&self, fs: &HostFs, target: &ProcessRef, _: &Meter) -> Reading<LimitsInfo> {
        let name = source(*target, "limits");
        let text = match fs.read_file(&fs.proc(&format!("{}/limits", target.pid)), 8_192) {
            Ok(text) => text,
            Err(why) => return Reading::unavailable(why, &name),
        };
        let mut info = LimitsInfo {
            open_files_soft: None,
            open_files_hard: None,
            processes_soft: None,
            processes_hard: None,
        };
        for line in text.text.lines() {
            let target_row = if line.starts_with("Max open files") {
                Some(true)
            } else if line.starts_with("Max processes") {
                Some(false)
            } else {
                None
            };
            let Some(files) = target_row else { continue };
            let fields: Vec<&str> = line.split_whitespace().collect();
            let count = fields.len();
            let at = |back: usize| {
                count.checked_sub(back).and_then(|i| fields.get(i)).and_then(|f| limit(f))
            };
            let (soft, hard) = (at(3), at(2));
            if files {
                (info.open_files_soft, info.open_files_hard) = (soft, hard);
            } else {
                (info.processes_soft, info.processes_hard) = (soft, hard);
            }
        }
        Reading::observed(info, vec![name])
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct FdSummary {
    pub total: usize,
    pub sockets: usize,
    pub pipes: usize,
    pub anonymous: usize,
    pub files: usize,
    pub other: usize,
    pub top_files: Vec<(String, usize)>,
}

pub(crate) struct Fd;

impl Probe for Fd {
    type Input = ProcessRef;
    type Output = FdSummary;

    fn spec(&self) -> ProbeSpec {
        ProbeSpec::new("fd_summary", CostClass::C2, RiskClass::ReadOnlySensitive)
    }

    fn read(&self, fs: &HostFs, target: &ProcessRef, meter: &Meter) -> Reading<FdSummary> {
        let directory = fs.proc(&format!("{}/fd", target.pid));
        let name = source(*target, "fd");
        let names = match fs.list_directory(&directory, FD_LISTING_CAP) {
            Ok(names) => names,
            Err(why) => return Reading::unavailable(why, &name),
        };
        let mut summary = FdSummary {
            total: names.names.len(),
            sockets: 0,
            pipes: 0,
            anonymous: 0,
            files: 0,
            other: 0,
            top_files: Vec::new(),
        };
        let mut per_file: BTreeMap<String, usize> = BTreeMap::new();
        let mut cut = names.truncated;
        for (index, entry) in names.names.iter().enumerate() {
            if index >= FD_LINK_CAP || meter.expired() {
                cut = true;
                break;
            }
            let Ok(link) = fs.read_link(&directory.join(entry)) else {
                summary.other += 1;
                continue;
            };
            if link.starts_with("socket:") {
                summary.sockets += 1;
            } else if link.starts_with("pipe:") {
                summary.pipes += 1;
            } else if link.starts_with("anon_inode:") {
                summary.anonymous += 1;
            } else if link.starts_with('/') {
                summary.files += 1;
                *per_file.entry(crate::runner::clean(&link, 128)).or_default() += 1;
            } else {
                summary.other += 1;
            }
        }
        let mut ranked: Vec<(String, usize)> = per_file.into_iter().collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        ranked.truncate(5);
        summary.top_files = ranked;
        if cut {
            return Reading::partial(
                summary,
                vec![name],
                "the descriptor list or the time budget was cut",
            );
        }
        Reading::observed(summary, vec![name])
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct SmapsInfo {
    #[serde(rename = "rss_bytes")]
    pub rss: Option<u64>,
    pub pss_bytes: Option<u64>,
    pub anonymous_bytes: Option<u64>,
    pub swap_bytes: Option<u64>,
}

pub(crate) struct Smaps;

impl Probe for Smaps {
    type Input = ProcessRef;
    type Output = SmapsInfo;

    fn spec(&self) -> ProbeSpec {
        ProbeSpec::new("smaps_rollup", CostClass::C3, RiskClass::ReadOnly)
    }

    fn read(&self, fs: &HostFs, target: &ProcessRef, _: &Meter) -> Reading<SmapsInfo> {
        let name = source(*target, "smaps_rollup");
        let text = match fs.read_file(&fs.proc(&format!("{}/smaps_rollup", target.pid)), 8_192) {
            Ok(text) => text,
            Err(why) => return Reading::unavailable(why, &name),
        };
        let mut info =
            SmapsInfo { rss: None, pss_bytes: None, anonymous_bytes: None, swap_bytes: None };
        for (key, value) in pairs(&text.text) {
            match key {
                "Rss" => info.rss = kib(value),
                "Pss" => info.pss_bytes = kib(value),
                "Anonymous" => info.anonymous_bytes = kib(value),
                "Swap" => info.swap_bytes = kib(value),
                _ => {}
            }
        }
        Reading::observed(info, vec![name])
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct StackInfo {
    pub frames: Vec<String>,
}

pub(crate) struct Stack;

impl Probe for Stack {
    type Input = ProcessRef;
    type Output = StackInfo;

    fn spec(&self) -> ProbeSpec {
        ProbeSpec::new("stack", CostClass::C1, RiskClass::ReadOnlySensitive)
    }

    fn read(&self, fs: &HostFs, target: &ProcessRef, _: &Meter) -> Reading<StackInfo> {
        let name = source(*target, "stack");
        let text = match fs.read_file(&fs.proc(&format!("{}/stack", target.pid)), 4_096) {
            Ok(text) => text,
            Err(why) => return Reading::unavailable(why, &name),
        };
        let all: Vec<String> =
            text.text.lines().map(|line| crate::runner::clean(line, 96)).collect();
        let cut = all.len() > STACK_LINES;
        let frames = all.into_iter().take(STACK_LINES).collect();
        let info = StackInfo { frames };
        if cut || text.truncated {
            Reading::partial(info, vec![name], "the stack is longer than the bound")
        } else {
            Reading::observed(info, vec![name])
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct MountEntry {
    pub mount_point: String,
    pub fstype: String,
    pub source: String,
}

pub(crate) struct Mountinfo;

impl Probe for Mountinfo {
    type Input = ProcessRef;
    type Output = Vec<MountEntry>;

    fn spec(&self) -> ProbeSpec {
        ProbeSpec::new("mountinfo", CostClass::C1, RiskClass::ReadOnlySensitive)
    }

    fn read(&self, fs: &HostFs, target: &ProcessRef, _: &Meter) -> Reading<Vec<MountEntry>> {
        let name = source(*target, "mountinfo");
        let text = match fs.read_file(&fs.proc(&format!("{}/mountinfo", target.pid)), 65_536) {
            Ok(text) => text,
            Err(why) => return Reading::unavailable(why, &name),
        };
        let mut entries = Vec::new();
        for line in text.text.lines() {
            let fields: Vec<&str> = line.split(' ').collect();
            let Some(dash) = fields.iter().position(|field| *field == "-") else { continue };
            let (Some(point), Some(fstype), Some(origin)) =
                (fields.get(4), fields.get(dash + 1), fields.get(dash + 2))
            else {
                continue;
            };
            entries.push(MountEntry {
                mount_point: crate::runner::clean(&unescape(point), 128),
                fstype: crate::runner::clean(fstype, 32),
                source: crate::runner::clean(&unescape(origin), 128),
            });
        }
        let cut = entries.len() > 64 || text.truncated;
        entries.truncate(64);
        if cut {
            Reading::partial(entries, vec![name], "only the first 64 mounts are listed")
        } else {
            Reading::observed(entries, vec![name])
        }
    }
}

pub(crate) fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let octal = bytes.get(index + 1..index + 4).filter(|digits| {
            bytes[index] == b'\\' && digits.iter().all(|d| (b'0'..=b'7').contains(d))
        });
        if let Some(digits) = octal {
            let value = digits.iter().fold(0_u32, |acc, d| acc * 8 + u32::from(d - b'0'));
            out.push(u8::try_from(value).unwrap_or(b'?'));
            index += 4;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
