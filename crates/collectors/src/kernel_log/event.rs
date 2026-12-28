use sysora_telemetry::Timestamp;

use super::record::Record;

const OOM_CONTEXT_WINDOW: u64 = 4_096;
const NAME_LIMIT: usize = 32;
const PATH_LIMIT: usize = 256;
const OOM_CONTEXT_KEYS: [&str; 9] = [
    "constraint",
    "nodemask",
    "cpuset",
    "mems_allowed",
    "oom_memcg",
    "task_memcg",
    "task",
    "pid",
    "uid",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Evidence {
    pub boot_id: String,
    pub sequence: u64,
    pub micros: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KernelEvent {
    pub at: Timestamp,
    pub evidence: Evidence,
    pub kind: KernelEventKind,
}

impl KernelEvent {
    pub fn fields(&self) -> Vec<(&'static str, String)> {
        let mut fields = self.kind.fields();
        fields.push(("boot_id", self.evidence.boot_id.clone()));
        fields.push(("sequence", self.evidence.sequence.to_string()));
        fields.push(("kernel_micros", self.evidence.micros.to_string()));
        fields
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KernelEventKind {
    OomKill(OomKill),
    BlockIoError(BlockIoError),
    FilesystemError(FilesystemError),
    HardwareError(HardwareError),
    Segfault(Segfault),
    Lockup(Lockup),
    AllocationFailure(AllocationFailure),
}

impl KernelEventKind {
    pub const fn name(&self) -> &'static str {
        match self {
            Self::OomKill(_) => "oom_kill",
            Self::BlockIoError(_) => "block_io_error",
            Self::FilesystemError(_) => "filesystem_error",
            Self::HardwareError(_) => "hardware_error",
            Self::Segfault(_) => "segfault",
            Self::Lockup(_) => "lockup",
            Self::AllocationFailure(_) => "allocation_failure",
        }
    }

    pub fn fields(&self) -> Vec<(&'static str, String)> {
        let mut fields = Vec::new();
        match self {
            Self::OomKill(kill) => {
                fields.push(("pid", kill.process_id.to_string()));
                fields.push(("comm", kill.command.clone()));
                fields.push(("scope", kill.scope.as_str().to_owned()));
                push_number(&mut fields, "uid", kill.user_id);
                push_number(&mut fields, "anon_rss_kib", kill.anon_rss_kib);
                push_number(&mut fields, "file_rss_kib", kill.file_rss_kib);
                push_number(&mut fields, "shmem_rss_kib", kill.shmem_rss_kib);
                push_number(&mut fields, "total_vm_kib", kill.total_vm_kib);
                if let Some(context) = &kill.context {
                    fields.push(("constraint", context.constraint.clone()));
                    push_text(&mut fields, "oom_cgroup", context.oom_cgroup.as_deref());
                    push_text(&mut fields, "task_cgroup", context.task_cgroup.as_deref());
                }
            }
            Self::BlockIoError(error) => {
                fields.push(("device", error.device.clone()));
                push_text(&mut fields, "status", error.status.as_deref());
                push_number(&mut fields, "sector", error.sector);
                push_text(&mut fields, "operation", error.operation.as_deref());
                fields.push(("layer", error.layer.as_str().to_owned()));
            }
            Self::FilesystemError(error) => {
                fields.push(("family", error.family.as_str().to_owned()));
                fields.push(("device", error.device.clone()));
                fields.push(("effect", error.effect.as_str().to_owned()));
            }
            Self::HardwareError(error) => {
                fields.push(("source", error.source.as_str().to_owned()));
                push_number(&mut fields, "cpu", error.cpu);
                push_number(&mut fields, "bank", error.bank);
                push_number(&mut fields, "controller", error.controller);
                push_number(&mut fields, "count", error.count);
                if let Some(corrected) = error.corrected {
                    fields.push(("corrected", corrected.to_string()));
                }
            }
            Self::Segfault(fault) => {
                fields.push(("pid", fault.process_id.to_string()));
                fields.push(("comm", fault.command.clone()));
                fields.push(("fault", fault.fault.as_str().to_owned()));
                push_number(&mut fields, "error_code", fault.error_code);
                push_number(&mut fields, "cpu", fault.cpu);
            }
            Self::Lockup(lockup) => {
                fields.push(("lockup", lockup.kind.as_str().to_owned()));
                push_number(&mut fields, "cpu", lockup.cpu);
                push_number(&mut fields, "seconds", lockup.seconds);
                push_number(&mut fields, "pid", lockup.process_id);
                push_text(&mut fields, "comm", lockup.command.as_deref());
            }
            Self::AllocationFailure(failure) => {
                fields.push(("comm", failure.command.clone()));
                fields.push(("order", failure.order.to_string()));
            }
        }
        fields
    }
}

fn push_number<T: ToString>(
    fields: &mut Vec<(&'static str, String)>,
    name: &'static str,
    value: Option<T>,
) {
    if let Some(value) = value {
        fields.push((name, value.to_string()));
    }
}

fn push_text(fields: &mut Vec<(&'static str, String)>, name: &'static str, value: Option<&str>) {
    if let Some(value) = value {
        fields.push((name, value.to_owned()));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OomScope {
    System,
    MemoryCgroup,
}

impl OomScope {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::MemoryCgroup => "memory_cgroup",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OomContext {
    pub constraint: String,
    pub oom_cgroup: Option<String>,
    pub task_cgroup: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OomKill {
    pub process_id: u32,
    pub command: String,
    pub scope: OomScope,
    pub user_id: Option<u32>,
    pub total_vm_kib: Option<u64>,
    pub anon_rss_kib: Option<u64>,
    pub file_rss_kib: Option<u64>,
    pub shmem_rss_kib: Option<u64>,
    pub context: Option<OomContext>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockLayer {
    Request,
    Buffer,
}

impl BlockLayer {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Buffer => "buffer",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockIoError {
    pub layer: BlockLayer,
    pub device: String,
    pub status: Option<String>,
    pub sector: Option<u64>,
    pub operation: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilesystemFamily {
    Ext4,
    Xfs,
    Btrfs,
}

impl FilesystemFamily {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ext4 => "ext4",
            Self::Xfs => "xfs",
            Self::Btrfs => "btrfs",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilesystemEffect {
    Error,
    ReadOnly,
    Shutdown,
}

impl FilesystemEffect {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::ReadOnly => "read_only",
            Self::Shutdown => "shutdown",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilesystemError {
    pub family: FilesystemFamily,
    pub device: String,
    pub effect: FilesystemEffect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HardwareSource {
    MachineCheck,
    MachineCheckLogged,
    Edac,
}

impl HardwareSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MachineCheck => "machine_check",
            Self::MachineCheckLogged => "machine_check_logged",
            Self::Edac => "edac",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HardwareError {
    pub source: HardwareSource,
    pub cpu: Option<u32>,
    pub bank: Option<u32>,
    pub controller: Option<u32>,
    pub count: Option<u32>,
    pub corrected: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaultKind {
    Segfault,
    GeneralProtection,
    Trap,
}

impl FaultKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Segfault => "segfault",
            Self::GeneralProtection => "general_protection",
            Self::Trap => "trap",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segfault {
    pub process_id: u32,
    pub command: String,
    pub fault: FaultKind,
    pub error_code: Option<u64>,
    pub cpu: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockupKind {
    Soft,
    Hard,
    HungTask,
    RcuStall,
}

impl LockupKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Soft => "soft",
            Self::Hard => "hard",
            Self::HungTask => "hung_task",
            Self::RcuStall => "rcu_stall",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lockup {
    pub kind: LockupKind,
    pub cpu: Option<u32>,
    pub seconds: Option<u64>,
    pub process_id: Option<u32>,
    pub command: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllocationFailure {
    pub command: String,
    pub order: u32,
}

#[derive(Debug, Default)]
pub struct Classifier {
    pending: Option<Pending>,
}

#[derive(Debug)]
struct Pending {
    sequence: u64,
    process_id: u32,
    context: OomContext,
}

impl Classifier {
    pub fn classify(&mut self, record: &Record) -> Option<KernelEventKind> {
        let message = record.message.as_str();
        if let Some((process_id, context)) = oom_context(message) {
            self.pending = Some(Pending { sequence: record.sequence, process_id, context });
            return None;
        }
        if let Some(mut kill) = oom_kill(message) {
            kill.context = self
                .pending
                .take()
                .filter(|pending| {
                    pending.process_id == kill.process_id
                        && record.sequence.saturating_sub(pending.sequence) <= OOM_CONTEXT_WINDOW
                })
                .map(|pending| pending.context);
            return Some(KernelEventKind::OomKill(kill));
        }
        block_io_error(message)
            .map(KernelEventKind::BlockIoError)
            .or_else(|| filesystem_error(message).map(KernelEventKind::FilesystemError))
            .or_else(|| hardware_error(message).map(KernelEventKind::HardwareError))
            .or_else(|| segfault(message).map(KernelEventKind::Segfault))
            .or_else(|| lockup(message).map(KernelEventKind::Lockup))
            .or_else(|| allocation_failure(message).map(KernelEventKind::AllocationFailure))
    }
}

fn limited(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

fn digits(text: &str) -> &str {
    &text[..text.find(|character: char| !character.is_ascii_digit()).unwrap_or(text.len())]
}

fn number_at<T: std::str::FromStr>(text: &str) -> Option<T> {
    digits(text).parse().ok()
}

fn number_after<T: std::str::FromStr>(text: &str, marker: &str) -> Option<T> {
    number_at(text.split_once(marker)?.1)
}

fn hex_after(text: &str, marker: &str) -> Option<u64> {
    let rest = text.split_once(marker)?.1;
    let rest = rest.strip_prefix("0x").unwrap_or(rest);
    let end = rest.find(|character: char| !character.is_ascii_hexdigit()).unwrap_or(rest.len());
    u64::from_str_radix(&rest[..end], 16).ok()
}

fn oom_context(message: &str) -> Option<(u32, OomContext)> {
    let line = message.strip_prefix("oom-kill:")?;
    let mut fields: Vec<(&str, String)> = Vec::new();
    for token in line.split(',') {
        let starts_field = token
            .split_once('=')
            .filter(|(key, _)| OOM_CONTEXT_KEYS.contains(key))
            .map(|(key, value)| (key, value.to_owned()));
        match (starts_field, fields.last_mut()) {
            (Some(field), _) => fields.push(field),
            (None, Some((_, value))) => {
                value.push(',');
                value.push_str(token);
            }
            (None, None) => return None,
        }
    }
    let value =
        |wanted: &str| fields.iter().find(|(key, _)| *key == wanted).map(|(_, value)| value);
    let process_id = value("pid")?.parse().ok()?;
    let constraint = value("constraint")?;
    Some((
        process_id,
        OomContext {
            constraint: limited(constraint, NAME_LIMIT),
            oom_cgroup: value("oom_memcg").map(|path| limited(path, PATH_LIMIT)),
            task_cgroup: value("task_memcg").map(|path| limited(path, PATH_LIMIT)),
        },
    ))
}

fn oom_kill(message: &str) -> Option<OomKill> {
    let (prefix, rest) = message.split_once(": Killed process ")?;
    let scope = if prefix.starts_with("Memory cgroup out of memory") {
        OomScope::MemoryCgroup
    } else if prefix.starts_with("Out of memory") {
        OomScope::System
    } else {
        return None;
    };
    let (process_id, rest) = rest.split_once(" (")?;
    let (command, sizes) = rest.split_once(") total-vm:")?;
    Some(OomKill {
        process_id: process_id.parse().ok()?,
        command: limited(command, NAME_LIMIT),
        scope,
        user_id: number_after(sizes, "UID:"),
        total_vm_kib: number_at(sizes),
        anon_rss_kib: number_after(sizes, "anon-rss:"),
        file_rss_kib: number_after(sizes, "file-rss:"),
        shmem_rss_kib: number_after(sizes, "shmem-rss:"),
        context: None,
    })
}

fn block_io_error(message: &str) -> Option<BlockIoError> {
    if let Some((before, rest)) = message.split_once(" error, dev ") {
        let status = before.rsplit(": ").next().filter(|status| !status.is_empty());
        let (device, rest) = rest.split_once(", sector ")?;
        let operation = rest
            .split_once(":(")
            .and_then(|(_, tail)| tail.split_once(')'))
            .map(|(name, _)| limited(name, NAME_LIMIT));
        return Some(BlockIoError {
            layer: BlockLayer::Request,
            device: limited(device, NAME_LIMIT),
            status: status.map(|status| limited(status, NAME_LIMIT)),
            sector: number_at(rest),
            operation,
        });
    }
    let rest = message.strip_prefix("Buffer I/O error on dev ")?;
    let (device, _) = rest.split_once(',')?;
    Some(BlockIoError {
        layer: BlockLayer::Buffer,
        device: limited(device, NAME_LIMIT),
        status: None,
        sector: number_after(rest, "logical block "),
        operation: None,
    })
}

fn filesystem_error(message: &str) -> Option<FilesystemError> {
    let named = |family, device: &str, effect| FilesystemError {
        family,
        device: limited(device, NAME_LIMIT),
        effect,
    };
    if let Some(rest) = message.strip_prefix("EXT4-fs error (device ") {
        return Some(named(
            FilesystemFamily::Ext4,
            rest.split(')').next()?,
            FilesystemEffect::Error,
        ));
    }
    if let Some(rest) = message.strip_prefix("EXT4-fs (") {
        let (device, text) = rest.split_once("): ")?;
        return text
            .starts_with("Remounting filesystem read-only")
            .then(|| named(FilesystemFamily::Ext4, device, FilesystemEffect::ReadOnly));
    }
    if let Some(rest) = message.strip_prefix("XFS (") {
        let (device, text) = rest.split_once("): ")?;
        let effect =
            if text.contains("Shutting down filesystem") || text.contains("has been shut down") {
                FilesystemEffect::Shutdown
            } else if text.contains("Corruption detected")
                || text.contains("Metadata corruption detected")
                || text.contains("metadata I/O error")
            {
                FilesystemEffect::Error
            } else {
                return None;
            };
        return Some(named(FilesystemFamily::Xfs, device, effect));
    }
    let rest = message
        .strip_prefix("BTRFS error (device ")
        .or_else(|| message.strip_prefix("BTRFS: error (device "))
        .map(|rest| (rest, FilesystemEffect::Error))
        .or_else(|| {
            let rest = message.strip_prefix("BTRFS info (device ")?;
            rest.contains("): forced readonly").then_some((rest, FilesystemEffect::ReadOnly))
        })?;
    let device = rest.0.split([')', ' ']).next()?;
    Some(named(FilesystemFamily::Btrfs, device, rest.1))
}

fn hardware_error(message: &str) -> Option<HardwareError> {
    if let Some((_, rest)) = message.split_once("[Hardware Error]: ") {
        if rest.starts_with("Machine check events logged") {
            return Some(HardwareError {
                source: HardwareSource::MachineCheckLogged,
                cpu: None,
                bank: None,
                controller: None,
                count: None,
                corrected: None,
            });
        }
        let cpu = number_at(rest.strip_prefix("CPU ")?);
        rest.contains(": Machine Check").then(|| HardwareError {
            source: HardwareSource::MachineCheck,
            cpu,
            bank: number_after(rest, " Bank "),
            controller: None,
            count: None,
            corrected: None,
        })
    } else {
        let rest = message.strip_prefix("EDAC MC")?;
        let (controller, rest) = rest.split_once(": ")?;
        let (count, rest) = rest.split_once(' ')?;
        let corrected = match rest.split(' ').next()? {
            "CE" => true,
            "UE" => false,
            _ => return None,
        };
        Some(HardwareError {
            source: HardwareSource::Edac,
            cpu: None,
            bank: None,
            controller: controller.parse().ok(),
            count: count.parse().ok(),
            corrected: Some(corrected),
        })
    }
}

fn segfault(message: &str) -> Option<Segfault> {
    let (marker, fault) = [
        ("]: segfault at ", FaultKind::Segfault),
        ("] general protection fault ", FaultKind::GeneralProtection),
        ("] trap ", FaultKind::Trap),
    ]
    .into_iter()
    .find(|(marker, _)| message.contains(marker))?;
    let (head, tail) = message.split_once(marker)?;
    let head = head.rsplit_once(": ").map_or(head, |(_, name)| name);
    let (command, process_id) = head.rsplit_once('[')?;
    Some(Segfault {
        process_id: process_id.parse().ok()?,
        command: limited(command, NAME_LIMIT),
        fault,
        error_code: hex_after(tail, " error ").or_else(|| hex_after(tail, " error:")),
        cpu: number_after(tail, " likely on CPU "),
    })
}

fn lockup(message: &str) -> Option<Lockup> {
    if let Some(rest) = message.split_once("BUG: soft lockup - CPU#").map(|(_, rest)| rest) {
        let task =
            rest.split_once('[').and_then(|(_, tail)| tail.split_once(']')).map(|(task, _)| task);
        let (command, process_id) = match task.and_then(|task| task.rsplit_once(':')) {
            Some((command, pid)) => (Some(limited(command, NAME_LIMIT)), pid.parse().ok()),
            None => (None, None),
        };
        return Some(Lockup {
            kind: LockupKind::Soft,
            cpu: number_at(rest),
            seconds: number_after(rest, "stuck for "),
            process_id,
            command,
        });
    }
    if let Some((_, rest)) = message.split_once("Watchdog detected hard LOCKUP on cpu ") {
        return Some(Lockup {
            kind: LockupKind::Hard,
            cpu: number_at(rest),
            seconds: None,
            process_id: None,
            command: None,
        });
    }
    if let Some(rest) = message.strip_prefix("INFO: task ") {
        let (task, tail) = rest.split_once(" blocked for more than ")?;
        let (command, process_id) = task.rsplit_once(':')?;
        return Some(Lockup {
            kind: LockupKind::HungTask,
            cpu: None,
            seconds: number_at(tail),
            process_id: process_id.parse().ok(),
            command: Some(limited(command, NAME_LIMIT)),
        });
    }
    let rcu = message.contains("INFO: ")
        && (message.contains(" self-detected stall on CPU")
            || message.contains(" detected stalls on CPUs/tasks"));
    rcu.then_some(Lockup {
        kind: LockupKind::RcuStall,
        cpu: None,
        seconds: None,
        process_id: None,
        command: None,
    })
}

fn allocation_failure(message: &str) -> Option<AllocationFailure> {
    let (command, rest) = message.split_once(": page allocation failure: order:")?;
    Some(AllocationFailure { command: limited(command, NAME_LIMIT), order: number_at(rest)? })
}

#[cfg(test)]
mod tests {
    use super::{
        BlockLayer, Classifier, FaultKind, FilesystemEffect, FilesystemFamily, HardwareSource,
        KernelEventKind, LockupKind, OomScope,
    };
    use crate::kernel_log::record::parse;

    fn classify(lines: &[&str]) -> Vec<KernelEventKind> {
        let mut classifier = Classifier::default();
        lines
            .iter()
            .enumerate()
            .filter_map(|(index, line)| {
                let record = parse(format!("3,{index},1000,-;{line}\n").as_bytes()).unwrap();
                classifier.classify(&record)
            })
            .collect()
    }

    fn one(line: &str) -> KernelEventKind {
        let mut events = classify(&[line]);
        assert_eq!(events.len(), 1, "{line}");
        events.remove(0)
    }

    const KILL: &str = "Out of memory: Killed process 4242 (worker one) total-vm:1048576kB, anon-rss:524288kB, file-rss:1024kB, shmem-rss:16kB, UID:1000 pgtables:2048kB oom_score_adj:300";

    #[test]
    fn an_oom_kill_gives_the_victim_and_its_sizes_as_fields() {
        let KernelEventKind::OomKill(kill) = one(KILL) else { panic!("not an oom kill") };
        assert_eq!(kill.process_id, 4242);
        assert_eq!(kill.command, "worker one");
        assert_eq!(kill.scope, OomScope::System);
        assert_eq!(kill.user_id, Some(1000));
        assert_eq!(kill.total_vm_kib, Some(1_048_576));
        assert_eq!(kill.anon_rss_kib, Some(524_288));
        assert_eq!(kill.file_rss_kib, Some(1_024));
        assert_eq!(kill.shmem_rss_kib, Some(16));
        assert_eq!(kill.context, None);
    }

    #[test]
    fn a_memory_cgroup_kill_is_told_apart_and_the_kernel_variant_is_accepted() {
        let line = KILL.replace("Out of memory", "Memory cgroup out of memory");
        let KernelEventKind::OomKill(kill) = one(&line) else { panic!("not an oom kill") };
        assert_eq!(kill.scope, OomScope::MemoryCgroup);
        let line = KILL.replace("Out of memory:", "Out of memory (oom_kill_allocating_task):");
        assert!(matches!(one(&line), KernelEventKind::OomKill(_)));
    }

    #[test]
    fn the_context_line_before_the_kill_adds_the_cgroups_and_the_constraint() {
        let context = "oom-kill:constraint=CONSTRAINT_MEMCG,nodemask=(null),cpuset=/,mems_allowed=0,oom_memcg=/system.slice/a.service,task_memcg=/system.slice/a.service/job,task=worker one,pid=4242,uid=1000";
        let events = classify(&[context, KILL]);
        assert_eq!(events.len(), 1);
        let KernelEventKind::OomKill(kill) = &events[0] else { panic!("not an oom kill") };
        let context = kill.context.as_ref().unwrap();
        assert_eq!(context.constraint, "CONSTRAINT_MEMCG");
        assert_eq!(context.oom_cgroup.as_deref(), Some("/system.slice/a.service"));
        assert_eq!(context.task_cgroup.as_deref(), Some("/system.slice/a.service/job"));
    }

    #[test]
    fn a_context_for_another_process_or_from_long_before_is_not_attached() {
        let context = "oom-kill:constraint=CONSTRAINT_NONE,nodemask=(null),task=x,pid=1,uid=0";
        let events = classify(&[context, KILL]);
        let KernelEventKind::OomKill(kill) = &events[0] else { panic!("not an oom kill") };
        assert_eq!(kill.context, None);
        let mut classifier = Classifier::default();
        let first = parse(
            "3,10,1,-;oom-kill:constraint=CONSTRAINT_NONE,nodemask=(null),task=w,pid=4242,uid=0\n"
                .as_bytes(),
        )
        .unwrap();
        assert_eq!(classifier.classify(&first), None);
        let late = parse(format!("3,{},1,-;{KILL}\n", 10 + 5_000).as_bytes()).unwrap();
        let Some(KernelEventKind::OomKill(kill)) = classifier.classify(&late) else {
            panic!("not an oom kill")
        };
        assert_eq!(kill.context, None);
    }

    #[test]
    fn a_cgroup_path_with_a_comma_stays_in_one_field() {
        let context = "oom-kill:constraint=CONSTRAINT_MEMCG,nodemask=(null),oom_memcg=/a,b,task_memcg=/a,b/c,task=t,pid=4242,uid=0";
        let events = classify(&[context, KILL]);
        let KernelEventKind::OomKill(kill) = &events[0] else { panic!("not an oom kill") };
        assert_eq!(kill.context.as_ref().unwrap().oom_cgroup.as_deref(), Some("/a,b"));
        assert_eq!(kill.context.as_ref().unwrap().task_cgroup.as_deref(), Some("/a,b/c"));
    }

    #[test]
    fn a_victim_name_cannot_forge_the_sizes() {
        let line = "Out of memory: Killed process 7 (a) total-vm:5kB, anon-rss:9kB) total-vm:99kB, anon-rss:1kB, file-rss:2kB, shmem-rss:3kB, UID:4 pgtables:1kB oom_score_adj:0";
        let KernelEventKind::OomKill(kill) = one(line) else { panic!("not an oom kill") };
        assert_eq!(kill.process_id, 7);
        assert_eq!(kill.total_vm_kib, Some(5));
        assert_eq!(kill.anon_rss_kib, Some(9));
    }

    #[test]
    fn block_errors_from_old_and_new_kernels_and_the_buffer_layer_are_read() {
        let KernelEventKind::BlockIoError(error) = one(
            "I/O error, dev sda, sector 123456 op 0x0:(READ) flags 0x0 phys_seg 1 prio class 2",
        ) else {
            panic!("not a block error")
        };
        assert_eq!(error.layer, BlockLayer::Request);
        assert_eq!(error.device, "sda");
        assert_eq!(error.status.as_deref(), Some("I/O"));
        assert_eq!(error.sector, Some(123_456));
        assert_eq!(error.operation.as_deref(), Some("READ"));
        let KernelEventKind::BlockIoError(error) = one(
            "blk_update_request: critical medium error, dev nvme0n1, sector 8 op 0x1:(WRITE) flags 0x800 phys_seg 2 prio class 0",
        ) else {
            panic!("not a block error")
        };
        assert_eq!(error.status.as_deref(), Some("critical medium"));
        assert_eq!(error.operation.as_deref(), Some("WRITE"));
        let KernelEventKind::BlockIoError(error) =
            one("Buffer I/O error on dev sda1, logical block 99, async page read")
        else {
            panic!("not a block error")
        };
        assert_eq!(
            (error.layer, error.device.as_str(), error.sector),
            (BlockLayer::Buffer, "sda1", Some(99))
        );
    }

    #[test]
    fn filesystem_errors_name_the_family_the_device_and_the_effect() {
        let cases = [
            (
                "EXT4-fs error (device sda1): ext4_find_entry:1455: inode #2: comm ls: reading directory lblock 0",
                FilesystemFamily::Ext4,
                "sda1",
                FilesystemEffect::Error,
            ),
            (
                "EXT4-fs (sda1): Remounting filesystem read-only",
                FilesystemFamily::Ext4,
                "sda1",
                FilesystemEffect::ReadOnly,
            ),
            (
                "XFS (dm-0): Metadata corruption detected at xfs_inode_buf_verify+0x1/0x2, xfs_inode block 0x40",
                FilesystemFamily::Xfs,
                "dm-0",
                FilesystemEffect::Error,
            ),
            (
                "XFS (dm-0): Log I/O Error (0x2) detected at xfs_fs_goingdown+0x1/0x2 (fs/xfs/xfs_fsops.c:1). Shutting down filesystem.",
                FilesystemFamily::Xfs,
                "dm-0",
                FilesystemEffect::Shutdown,
            ),
            (
                "BTRFS error (device sdb): parent transid verify failed on 123 wanted 5 found 4",
                FilesystemFamily::Btrfs,
                "sdb",
                FilesystemEffect::Error,
            ),
            (
                "BTRFS: error (device sdb) in btrfs_commit_transaction:1: errno=-5 IO failure",
                FilesystemFamily::Btrfs,
                "sdb",
                FilesystemEffect::Error,
            ),
            (
                "BTRFS info (device sdb): forced readonly",
                FilesystemFamily::Btrfs,
                "sdb",
                FilesystemEffect::ReadOnly,
            ),
        ];
        for (line, family, device, effect) in cases {
            let KernelEventKind::FilesystemError(error) = one(line) else {
                panic!("not a filesystem error: {line}")
            };
            assert_eq!(
                (error.family, error.device.as_str(), error.effect),
                (family, device, effect),
                "{line}"
            );
        }
        let quiet = [
            "EXT4-fs (sda1): mounted filesystem with ordered data mode",
            "XFS (dm-0): Mounting V5 Filesystem",
            "BTRFS info (device sdb): using crc32c checksum algorithm",
        ];
        for line in quiet {
            assert_eq!(classify(&[line]), Vec::new(), "{line}");
        }
    }

    #[test]
    fn machine_checks_and_memory_controller_errors_are_hardware_errors() {
        let KernelEventKind::HardwareError(error) = one(
            "mce: [Hardware Error]: CPU 3: Machine Check Exception: 4 Bank 5: be00000000800400",
        ) else {
            panic!("not a hardware error")
        };
        assert_eq!(
            (error.source, error.cpu, error.bank),
            (HardwareSource::MachineCheck, Some(3), Some(5))
        );
        let KernelEventKind::HardwareError(error) =
            one("mce: [Hardware Error]: Machine check events logged")
        else {
            panic!("not a hardware error")
        };
        assert_eq!(error.source, HardwareSource::MachineCheckLogged);
        let KernelEventKind::HardwareError(error) = one(
            "EDAC MC0: 1 CE memory read error on CPU_SrcID#0_Ha#0_Chan#1_DIMM#0 (channel:1 slot:0 page:0x1 offset:0x2 grain:32 syndrome:0x0)",
        ) else {
            panic!("not a hardware error")
        };
        assert_eq!(
            (error.source, error.controller, error.count, error.corrected),
            (HardwareSource::Edac, Some(0), Some(1), Some(true))
        );
        let KernelEventKind::HardwareError(error) =
            one("EDAC MC2: 3 UE memory read error on DIMM_A1 (page:0x1)")
        else {
            panic!("not a hardware error")
        };
        assert_eq!(
            (error.controller, error.count, error.corrected),
            (Some(2), Some(3), Some(false))
        );
        assert_eq!(
            classify(&["EDAC MC0: Giving out device to module sb_edac controller x"]),
            Vec::new()
        );
    }

    #[test]
    fn faults_report_the_process_the_error_code_and_the_cpu_but_not_the_addresses() {
        let KernelEventKind::Segfault(fault) = one(
            "app[1234]: segfault at 0 ip 000055d0c8a0 sp 00007ffd1a2b error 4 in libfoo.so[7f12+1000] likely on CPU 2 (core 1, socket 0)",
        ) else {
            panic!("not a segfault")
        };
        assert_eq!(
            (fault.process_id, fault.command.as_str(), fault.fault),
            (1234, "app", FaultKind::Segfault)
        );
        assert_eq!((fault.error_code, fault.cpu), (Some(4), Some(2)));
        assert!(!format!("{fault:?}").contains("55d0"));
        let KernelEventKind::Segfault(fault) =
            one("traps: srv[77] general protection fault ip:7f sp:7e error:0 in libc.so[1+2]")
        else {
            panic!("not a fault")
        };
        assert_eq!(
            (fault.process_id, fault.fault, fault.error_code),
            (77, FaultKind::GeneralProtection, Some(0))
        );
        let KernelEventKind::Segfault(fault) =
            one("traps: srv[78] trap invalid opcode ip:7f sp:7e error:0 in a.out[1+2]")
        else {
            panic!("not a fault")
        };
        assert_eq!(fault.fault, FaultKind::Trap);
    }

    #[test]
    fn lockups_stalls_and_hung_tasks_are_told_apart() {
        let KernelEventKind::Lockup(lockup) =
            one("watchdog: BUG: soft lockup - CPU#3 stuck for 23s! [kworker/3:1:1234]")
        else {
            panic!("not a lockup")
        };
        assert_eq!(
            (lockup.kind, lockup.cpu, lockup.seconds, lockup.process_id),
            (LockupKind::Soft, Some(3), Some(23), Some(1234))
        );
        assert_eq!(lockup.command.as_deref(), Some("kworker/3:1"));
        let KernelEventKind::Lockup(lockup) =
            one("NMI watchdog: Watchdog detected hard LOCKUP on cpu 5")
        else {
            panic!("not a lockup")
        };
        assert_eq!((lockup.kind, lockup.cpu), (LockupKind::Hard, Some(5)));
        let KernelEventKind::Lockup(lockup) =
            one("INFO: task jbd2/sda1-8:321 blocked for more than 120 seconds.")
        else {
            panic!("not a lockup")
        };
        assert_eq!(
            (lockup.kind, lockup.seconds, lockup.process_id),
            (LockupKind::HungTask, Some(120), Some(321))
        );
        assert_eq!(lockup.command.as_deref(), Some("jbd2/sda1-8"));
        for line in [
            "rcu: INFO: rcu_sched self-detected stall on CPU",
            "rcu: INFO: rcu_preempt detected stalls on CPUs/tasks:",
        ] {
            let KernelEventKind::Lockup(lockup) = one(line) else { panic!("not a stall") };
            assert_eq!(lockup.kind, LockupKind::RcuStall);
        }
    }

    #[test]
    fn an_allocation_failure_names_the_caller_and_the_order() {
        let KernelEventKind::AllocationFailure(failure) = one(
            "kworker/u8:2: page allocation failure: order:4, mode:0x40dc0(GFP_KERNEL|__GFP_COMP|__GFP_ZERO), nodemask=(null)",
        ) else {
            panic!("not an allocation failure")
        };
        assert_eq!((failure.command.as_str(), failure.order), ("kworker/u8:2", 4));
    }

    #[test]
    fn ordinary_messages_and_near_misses_are_not_events() {
        for line in [
            "NET: Registered protocol family 10",
            "Out of memory: Killed process",
            "Out of memory: Killed process x (a) total-vm:1kB",
            "Killed process 1 (a) total-vm:1kB",
            "something error, dev ,",
            "app[abc]: segfault at 0",
            "Buffer I/O error on dev",
            "oom-kill:",
            "oom-kill:constraint=x",
            "",
            "BUG: soft lockup - CPU#",
            "INFO: task blocked for more than 5 seconds.",
            "page allocation failure: order:1",
        ] {
            let events = classify(&[line]);
            assert!(
                events.iter().all(|event| !matches!(event, KernelEventKind::OomKill(_))),
                "{line}"
            );
        }
        assert_eq!(
            classify(&["NET: Registered protocol family 10", "usb 1-1: new high-speed USB device"]),
            Vec::new()
        );
    }

    #[test]
    fn the_event_fields_are_flat_text_with_the_evidence_next_to_them() {
        use sysora_telemetry::Timestamp;

        use super::{Evidence, KernelEvent};

        let KernelEventKind::OomKill(kill) = one(KILL) else { panic!("not an oom kill") };
        let event = KernelEvent {
            at: Timestamp::from_unix_millis(5),
            evidence: Evidence { boot_id: "boot".to_owned(), sequence: 9, micros: 77 },
            kind: KernelEventKind::OomKill(kill),
        };
        let fields = event.fields();
        assert_eq!(event.kind.name(), "oom_kill");
        assert!(fields.contains(&("pid", "4242".to_owned())));
        assert!(fields.contains(&("comm", "worker one".to_owned())));
        assert!(fields.contains(&("boot_id", "boot".to_owned())));
        assert!(fields.contains(&("sequence", "9".to_owned())));
        assert!(fields.contains(&("kernel_micros", "77".to_owned())));
    }

    #[test]
    fn random_text_never_panics_the_classifier() {
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let seeds = [
            KILL,
            "oom-kill:constraint=CONSTRAINT_MEMCG,nodemask=(null),oom_memcg=/a,task_memcg=/b,task=t,pid=4242,uid=0",
            "I/O error, dev sda, sector 123456 op 0x0:(READ) flags 0x0 phys_seg 1 prio class 2",
            "EDAC MC0: 1 CE memory read error on X (page:0x1)",
            "app[1234]: segfault at 0 ip 1 sp 2 error 4 likely on CPU 2",
            "watchdog: BUG: soft lockup - CPU#3 stuck for 23s! [kworker/3:1:1234]",
            "XFS (dm-0): Shutting down filesystem.",
        ];
        let mut classifier = Classifier::default();
        for round in 0..6_000_u64 {
            let seed = seeds[usize::try_from(next() % 7).unwrap()];
            let mut bytes = seed.as_bytes().to_vec();
            for _ in 0..=(next() % 5) {
                let at = usize::try_from(next() % u64::try_from(bytes.len()).unwrap()).unwrap();
                match next() % 3 {
                    0 => bytes[at] = b' ' + u8::try_from(next() % 90).unwrap(),
                    1 => {
                        bytes.remove(at);
                        if bytes.is_empty() {
                            bytes.push(b'x');
                        }
                    }
                    _ => bytes.insert(at, b'('),
                }
            }
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let line = format!("3,{round},1,-;{text}\n");
            if let Ok(record) = parse(line.as_bytes()) {
                let _ = classifier.classify(&record);
            }
        }
    }
}
