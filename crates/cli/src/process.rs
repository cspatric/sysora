use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use rustix::io::Errno;
use rustix::param::clock_ticks_per_second;
use rustix::process::{Pid, Signal, kill_process};
use sysora_telemetry::Timestamp;

use crate::render;

pub(crate) const AGENT_COMMAND: &str = "sysora";

const START_TOLERANCE: Duration = Duration::from_secs(60);
const STAT_FIELDS_AFTER_STATE: usize = 18;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stat {
    pub state: char,
    pub start_ticks: u64,
}

impl Stat {
    fn is_gone(self) -> bool {
        matches!(self.state, 'Z' | 'X' | 'x')
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Identity {
    Agent(Stat),
    Absent,
    Different(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Delivery {
    Sent,
    Gone,
    Denied,
}

pub(crate) fn parse_stat(text: &str) -> Option<Stat> {
    let rest = &text[text.rfind(')')? + 1..];
    let mut fields = rest.split_whitespace();
    let state = fields.next()?.chars().next()?;
    let start_ticks = fields.nth(STAT_FIELDS_AFTER_STATE)?.parse().ok()?;
    Some(Stat { state, start_ticks })
}

pub(crate) fn parse_boot_time(text: &str) -> Option<u64> {
    text.lines().find_map(|line| line.strip_prefix("btime ")?.trim().parse().ok())
}

#[derive(Clone, Debug)]
pub(crate) struct Proc {
    root: PathBuf,
    ticks_per_second: u64,
}

impl Proc {
    pub(crate) fn system() -> Self {
        Self::new("/proc", clock_ticks_per_second())
    }

    pub(crate) fn new(root: impl Into<PathBuf>, ticks_per_second: u64) -> Self {
        Self { root: root.into(), ticks_per_second }
    }

    fn entry(&self, pid: u32, file: &str) -> PathBuf {
        self.root.join(pid.to_string()).join(file)
    }

    fn stat(&self, pid: u32) -> Option<Stat> {
        parse_stat(&fs::read_to_string(self.entry(pid, "stat")).ok()?)
    }

    pub(crate) fn identify(&self, pid: u32, started_at: Timestamp) -> Identity {
        let Ok(text) = fs::read_to_string(self.entry(pid, "stat")) else {
            return Identity::Absent;
        };
        let Some(stat) = parse_stat(&text) else {
            return Identity::Different("its entry in /proc cannot be read".to_owned());
        };
        if stat.is_gone() {
            return Identity::Absent;
        }
        let name = fs::read_to_string(self.entry(pid, "comm")).unwrap_or_default();
        let name = name.trim_end();
        if name != AGENT_COMMAND {
            return Identity::Different(format!("the process is `{name}`, not `{AGENT_COMMAND}`"));
        }
        let boot =
            fs::read_to_string(self.root.join("stat")).ok().as_deref().and_then(parse_boot_time);
        let (Some(boot), true) = (boot, self.ticks_per_second > 0) else {
            return Identity::Different(
                "the start time of the process cannot be worked out".to_owned(),
            );
        };
        let begun = boot
            .saturating_mul(1_000)
            .saturating_add(stat.start_ticks.saturating_mul(1_000) / self.ticks_per_second);
        let begun = Timestamp::from_unix_millis(begun);
        let skew = begun.as_unix_millis().abs_diff(started_at.as_unix_millis());
        if u128::from(skew) > START_TOLERANCE.as_millis() {
            return Identity::Different(format!(
                "the process started at {}, but the agent that wrote the status started at {}",
                render::utc(begun),
                render::utc(started_at)
            ));
        }
        Identity::Agent(stat)
    }

    pub(crate) fn has_exited(&self, pid: u32, first: Stat) -> bool {
        self.stat(pid).is_none_or(|now| now.is_gone() || now.start_ticks != first.start_ticks)
    }
}

pub(crate) fn terminate(pid: u32) -> io::Result<Delivery> {
    deliver(pid, Signal::TERM)
}

pub(crate) fn hang_up(pid: u32) -> io::Result<Delivery> {
    deliver(pid, Signal::HUP)
}

fn deliver(pid: u32, signal: Signal) -> io::Result<Delivery> {
    let Some(target) = i32::try_from(pid).ok().and_then(Pid::from_raw) else {
        return Ok(Delivery::Gone);
    };
    match kill_process(target, signal) {
        Ok(()) => Ok(Delivery::Sent),
        Err(Errno::SRCH) => Ok(Delivery::Gone),
        Err(Errno::PERM) => Ok(Delivery::Denied),
        Err(other) => Err(other.into()),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use sysora_telemetry::Timestamp;

    use super::{Delivery, Identity, Proc, Stat, parse_boot_time, parse_stat, terminate};

    const TICKS: u64 = 100;
    const BOOT: u64 = 1_700_000_000;
    const BEGAN: u64 = 80;
    const BEGAN_TICKS: u64 = BEGAN * TICKS;

    fn stat_line(pid: u32, name: &str, state: char, start_ticks: u64) -> String {
        format!(
            "{pid} ({name}) {state} 1 {pid} {pid} 0 -1 4194560 100 0 0 0 5 3 0 0 20 0 4 0 {start_ticks} 12345678 900 18446744073709551615 1 1 0 0 0 0 0 0 0 0 0 0 17 2 0 0 0 0 0\n"
        )
    }

    fn proc_with(root: &Path, pid: u32, name: &str, state: char, start_ticks: u64) -> Proc {
        fs::create_dir_all(root.join(pid.to_string())).unwrap();
        fs::write(
            root.join(pid.to_string()).join("stat"),
            stat_line(pid, name, state, start_ticks),
        )
        .unwrap();
        fs::write(root.join(pid.to_string()).join("comm"), format!("{name}\n")).unwrap();
        fs::write(root.join("stat"), format!("cpu  1 2 3\nbtime {BOOT}\nprocesses 9\n")).unwrap();
        Proc::new(root, TICKS)
    }

    fn started(seconds_after_boot: u64) -> Timestamp {
        Timestamp::from_unix_millis((BOOT + seconds_after_boot) * 1_000)
    }

    #[test]
    fn the_state_and_the_start_time_are_read_from_the_stat_line() {
        assert_eq!(
            parse_stat(&stat_line(7, "sysora", 'S', 123_456)),
            Some(Stat { state: 'S', start_ticks: 123_456 })
        );
    }

    #[test]
    fn a_name_with_spaces_and_parentheses_does_not_shift_the_fields() {
        let line = stat_line(7, "we (ird) name", 'R', 99);
        assert_eq!(parse_stat(&line), Some(Stat { state: 'R', start_ticks: 99 }));
    }

    #[test]
    fn a_short_or_garbled_stat_line_is_not_parsed() {
        assert_eq!(parse_stat(""), None);
        assert_eq!(parse_stat("7 (sysora) S 1 2 3"), None);
        assert_eq!(parse_stat("7 sysora S"), None);
        let garbled = stat_line(7, "sysora", 'S', 1).replace(" 1 12345678", " x 12345678");
        assert_eq!(parse_stat(&garbled), None);
    }

    #[test]
    fn the_boot_time_is_the_btime_line() {
        assert_eq!(parse_boot_time("cpu 1\nbtime 1700000000\nprocesses 4\n"), Some(BOOT));
        assert_eq!(parse_boot_time("cpu 1\n"), None);
        assert_eq!(parse_boot_time("btime soon\n"), None);
    }

    #[test]
    fn the_agent_is_recognised_by_its_name_and_its_start_time() {
        let dir = tempfile::tempdir().unwrap();
        let proc = proc_with(dir.path(), 42, "sysora", 'S', BEGAN_TICKS);
        assert_eq!(
            proc.identify(42, started(BEGAN + 1)),
            Identity::Agent(Stat { state: 'S', start_ticks: BEGAN_TICKS })
        );
    }

    #[test]
    fn a_slow_start_within_the_tolerance_is_still_the_agent() {
        let dir = tempfile::tempdir().unwrap();
        let proc = proc_with(dir.path(), 42, "sysora", 'S', BEGAN_TICKS);
        assert!(matches!(proc.identify(42, started(BEGAN + 59)), Identity::Agent(_)));
        assert!(matches!(proc.identify(42, started(BEGAN - 59)), Identity::Agent(_)));
    }

    #[test]
    fn another_program_with_the_same_pid_is_never_taken_for_the_agent() {
        let dir = tempfile::tempdir().unwrap();
        let proc = proc_with(dir.path(), 42, "postgres", 'S', BEGAN_TICKS);
        let Identity::Different(reason) = proc.identify(42, started(BEGAN)) else {
            panic!("a foreign process was accepted");
        };
        assert!(reason.contains("`postgres`"), "{reason}");
    }

    #[test]
    fn a_process_that_started_long_before_or_after_the_status_is_not_the_agent() {
        let dir = tempfile::tempdir().unwrap();
        let proc = proc_with(dir.path(), 42, "sysora", 'S', BEGAN_TICKS);
        for at in [started(BEGAN + 61), started(BEGAN - 61)] {
            let Identity::Different(reason) = proc.identify(42, at) else {
                panic!("a recycled pid was accepted");
            };
            assert!(reason.contains("started at"), "{reason}");
        }
    }

    #[test]
    fn a_missing_a_zombie_or_a_dead_entry_is_absent() {
        let dir = tempfile::tempdir().unwrap();
        let proc = Proc::new(dir.path(), TICKS);
        assert_eq!(proc.identify(42, started(BEGAN)), Identity::Absent);
        proc_with(dir.path(), 42, "sysora", 'Z', BEGAN_TICKS);
        assert_eq!(proc.identify(42, started(BEGAN)), Identity::Absent);
        proc_with(dir.path(), 42, "sysora", 'X', BEGAN_TICKS);
        assert_eq!(proc.identify(42, started(BEGAN)), Identity::Absent);
    }

    #[test]
    fn an_unreadable_boot_time_or_clock_is_refused_and_never_guessed() {
        let dir = tempfile::tempdir().unwrap();
        proc_with(dir.path(), 42, "sysora", 'S', BEGAN_TICKS);
        let no_clock = Proc::new(dir.path(), 0);
        assert!(matches!(no_clock.identify(42, started(BEGAN)), Identity::Different(_)));
        fs::remove_file(dir.path().join("stat")).unwrap();
        let proc = Proc::new(dir.path(), TICKS);
        assert!(matches!(proc.identify(42, started(BEGAN)), Identity::Different(_)));
    }

    #[test]
    fn a_process_that_vanished_or_was_replaced_has_exited() {
        let dir = tempfile::tempdir().unwrap();
        let first = Stat { state: 'S', start_ticks: 5_000 };
        let proc = Proc::new(dir.path(), TICKS);
        assert!(proc.has_exited(42, first));
        proc_with(dir.path(), 42, "sysora", 'S', 5_000);
        assert!(!proc.has_exited(42, first));
        proc_with(dir.path(), 42, "sysora", 'Z', 5_000);
        assert!(proc.has_exited(42, first));
        proc_with(dir.path(), 42, "sysora", 'S', 9_999);
        assert!(proc.has_exited(42, first));
    }

    #[test]
    fn signalling_a_process_that_does_not_exist_reports_that_it_is_gone() {
        assert_eq!(terminate(u32::MAX).unwrap(), Delivery::Gone);
        assert_eq!(terminate(0).unwrap(), Delivery::Gone);
    }
}
