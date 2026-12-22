use std::fs;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rustix::process::Signal;

use super::parse::{AuditReport, analyze};
use crate::LabError;
use crate::engine::{signal, terminate, which};

const TRACED: &str = "execve,execveat,openat,open,creat,mkdir,mkdirat,unlink,unlinkat,rename,renameat,renameat2,connect";
const MAXIMUM_LOG_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Options {
    pub agent: PathBuf,
    pub work: PathBuf,
    pub seconds: u64,
}

fn child_of(pid: u32) -> Option<u32> {
    fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"))
        .ok()?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

pub fn audit(options: &Options) -> Result<AuditReport, LabError> {
    if which("strace").is_none() {
        return Err(LabError::Unsupported {
            fault: "audit".to_owned(),
            reason: "strace is not installed".to_owned(),
        });
    }
    fs::create_dir_all(&options.work).map_err(|error| LabError::io(&options.work, error))?;
    let work = options.work.canonicalize().map_err(|error| LabError::io(&options.work, error))?;
    let config = work.join("sysora.toml");
    let trace = work.join("trace.jsonl");
    fs::write(
        &config,
        format!(
            "[agent]\ninterval = \"1s\"\n\n[models]\nenabled = false\n\n[status]\nenabled = false\n\n\
             [recorder]\nenabled = true\npath = \"{}\"\nmax_bytes = 67108864\nkeep = 1\n",
            trace.display()
        ),
    )
    .map_err(|error| LabError::io(&config, error))?;
    let log = work.join("strace.log");
    let mut tracer = Command::new("strace")
        .args(["-f", "-qq", "-s", "256", "-e", &format!("trace={TRACED}"), "-o"])
        .arg(&log)
        .arg("--")
        .arg(&options.agent)
        .arg("--config")
        .arg(&config)
        .arg("run")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|error| LabError::Command {
            program: "strace".to_owned(),
            detail: error.to_string(),
        })?;
    let begun = Instant::now();
    let mut agent_pid = None;
    while begun.elapsed() < Duration::from_secs(options.seconds) {
        if agent_pid.is_none() {
            agent_pid = child_of(tracer.id());
        }
        if matches!(tracer.try_wait(), Ok(Some(_))) {
            return Err(LabError::Command {
                program: "strace".to_owned(),
                detail: "the traced agent stopped early; ptrace may be refused on this host"
                    .to_owned(),
            });
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if let Some(pid) = agent_pid {
        signal(pid, Signal::TERM);
    }
    let waited = Instant::now();
    while waited.elapsed() < Duration::from_secs(10) {
        if matches!(tracer.try_wait(), Ok(Some(_))) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    terminate(&mut tracer);
    let size = fs::metadata(&log).map_err(|error| LabError::io(&log, error))?.len();
    if size > MAXIMUM_LOG_BYTES {
        return Err(LabError::invalid("the strace log is larger than the audit accepts"));
    }
    let text = fs::read_to_string(&log).map_err(|error| LabError::io(&log, error))?;
    let report = analyze(&text, &[work]);
    let _ = fs::remove_file(&log);
    Ok(report)
}
