use std::fs;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rustix::param::clock_ticks_per_second;
use rustix::process::Signal;

use super::exec::output;
use super::records::CostRecord;
use super::session::{signal, terminate_group};
use crate::LabError;
use crate::util::sha256_hex;

const START_PATIENCE: Duration = Duration::from_secs(15);
const STOP_PATIENCE: Duration = Duration::from_secs(15);

#[derive(Debug)]
pub struct AgentProcess {
    wrapper: Child,
    pub holder: u32,
    started: Instant,
}

pub fn version(agent: &Path) -> Result<String, LabError> {
    let text = output(&agent.to_string_lossy(), &["--version".to_owned()])?;
    text.split_whitespace()
        .last()
        .map(str::to_owned)
        .ok_or_else(|| LabError::invalid("the agent printed no version"))
}

pub fn sha256_of(path: &Path) -> Result<String, LabError> {
    let bytes = fs::read(path).map_err(|error| LabError::io(path, error))?;
    Ok(sha256_hex(&bytes))
}

fn child_of(wrapper: u32) -> Option<u32> {
    let text = fs::read_to_string(format!("/proc/{wrapper}/task/{wrapper}/children")).ok()?;
    text.split_whitespace().next()?.parse().ok()
}

pub fn start(
    agent: &Path,
    config: &Path,
    log: &Path,
    trace: &Path,
    network: bool,
    deadline_seconds: u64,
) -> Result<AgentProcess, LabError> {
    let mut argv = vec![
        "-k".to_owned(),
        "5".to_owned(),
        deadline_seconds.to_string(),
        "unshare".to_owned(),
        "--user".to_owned(),
        "--map-root-user".to_owned(),
        "--mount".to_owned(),
        "--propagation".to_owned(),
        "private".to_owned(),
    ];
    if network {
        argv.push("--net".to_owned());
    }
    argv.push(agent.to_string_lossy().into_owned());
    argv.push("--config".to_owned());
    argv.push(config.to_string_lossy().into_owned());
    argv.push("run".to_owned());
    let log_file = fs::File::create(log).map_err(|error| LabError::io(log, error))?;
    let mut wrapper = Command::new("timeout")
        .args(&argv)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log_file)
        .process_group(0)
        .spawn()
        .map_err(|error| LabError::Command {
            program: "timeout".to_owned(),
            detail: error.to_string(),
        })?;
    let begun = Instant::now();
    while begun.elapsed() < START_PATIENCE {
        if let Ok(Some(status)) = wrapper.try_wait() {
            return Err(LabError::Command {
                program: "agent".to_owned(),
                detail: format!("exited at start with {status}, see {}", log.display()),
            });
        }
        let holder = child_of(wrapper.id());
        let recording = fs::metadata(trace).is_ok_and(|meta| meta.len() > 0);
        if let (Some(holder), true) = (holder, recording) {
            return Ok(AgentProcess { wrapper, holder, started: Instant::now() });
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    terminate_group(&mut wrapper);
    Err(LabError::Command {
        program: "agent".to_owned(),
        detail: format!("did not start recording within {} seconds", START_PATIENCE.as_secs()),
    })
}

impl AgentProcess {
    pub fn alive(&mut self) -> bool {
        matches!(self.wrapper.try_wait(), Ok(None))
    }

    pub fn cost(&self) -> CostRecord {
        let mut cost = read_cost(self.holder);
        cost.duration_seconds = Some(self.started.elapsed().as_secs_f64());
        cost
    }

    pub fn stop(mut self) {
        signal(self.holder, Signal::TERM);
        let begun = Instant::now();
        while begun.elapsed() < STOP_PATIENCE {
            if matches!(self.wrapper.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        terminate_group(&mut self.wrapper);
    }
}

impl Drop for AgentProcess {
    fn drop(&mut self) {
        if matches!(self.wrapper.try_wait(), Ok(None)) {
            terminate_group(&mut self.wrapper);
        }
    }
}

pub fn read_cost(pid: u32) -> CostRecord {
    let read = |name: &str| fs::read_to_string(format!("/proc/{pid}/{name}")).ok();
    parse_cost(
        read("stat").as_deref(),
        read("status").as_deref(),
        read("io").as_deref(),
        clock_ticks_per_second(),
    )
}

fn field(text: &str, key: &str) -> Option<u64> {
    text.lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))
        .and_then(|rest| rest.split_whitespace().next()?.parse().ok())
}

pub fn parse_cost(
    stat: Option<&str>,
    status: Option<&str>,
    io: Option<&str>,
    ticks: u64,
) -> CostRecord {
    let cpu_seconds = stat.and_then(|text| {
        let after = text.rsplit_once(')')?.1;
        let fields: Vec<&str> = after.split_whitespace().collect();
        let user: u64 = fields.get(11)?.parse().ok()?;
        let system: u64 = fields.get(12)?.parse().ok()?;
        if ticks == 0 {
            return None;
        }
        Some(
            f64::from(u32::try_from(user + system).unwrap_or(u32::MAX))
                / f64::from(u32::try_from(ticks).unwrap_or(1)),
        )
    });
    CostRecord {
        duration_seconds: None,
        cpu_seconds,
        peak_rss_kib: status.and_then(|text| field(text, "VmHWM")),
        threads: status.and_then(|text| field(text, "Threads")),
        voluntary_context_switches: status.and_then(|text| field(text, "voluntary_ctxt_switches")),
        written_bytes: io.and_then(|text| field(text, "write_bytes")),
    }
}

#[cfg(test)]
mod tests {
    use super::parse_cost;

    const STAT: &str = "42 (sysora) S 1 42 42 0 -1 4194560 100 0 0 0 150 50 0 0 20 0 9 0 100 1000 100 18446744073709551615";
    const STATUS: &str =
        "Name:\tsysora\nVmHWM:\t    6400 kB\nThreads:\t9\nvoluntary_ctxt_switches:\t4000\n";
    const IO: &str = "rchar: 1\nwchar: 2\nwrite_bytes: 456789\n";

    #[test]
    fn cost_is_read_from_proc_files() {
        let cost = parse_cost(Some(STAT), Some(STATUS), Some(IO), 100);
        assert_eq!(cost.cpu_seconds, Some(2.0));
        assert_eq!(cost.peak_rss_kib, Some(6400));
        assert_eq!(cost.threads, Some(9));
        assert_eq!(cost.voluntary_context_switches, Some(4000));
        assert_eq!(cost.written_bytes, Some(456_789));
    }

    #[test]
    fn a_missing_file_leaves_the_value_absent_not_zero() {
        let cost = parse_cost(None, None, None, 100);
        assert_eq!(cost.cpu_seconds, None);
        assert_eq!(cost.peak_rss_kib, None);
        assert_eq!(cost.written_bytes, None);
        assert_eq!(parse_cost(Some("garbage"), None, None, 100).cpu_seconds, None);
        assert_eq!(parse_cost(Some(STAT), None, None, 0).cpu_seconds, None);
    }
}
