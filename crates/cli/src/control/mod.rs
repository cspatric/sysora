mod lookup;
mod reload;
mod start;
mod stop;

use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

pub(crate) use lookup::{Lookup, lookup};
pub(crate) use reload::reload;
pub(crate) use start::{ensure_status_writable, start};
pub(crate) use stop::stop;

#[derive(Debug, Error)]
pub enum ControlError {
    #[error("an agent is already running (pid {pid}), stop it first with `sysora stop`")]
    AlreadyRunning { pid: u32 },
    #[error("cannot tell whether the agent that updates {} is running here: {reason}", .path.display())]
    Unverified { path: PathBuf, reason: String },
    #[error(
        "not allowed to stop process {pid}: it belongs to another user, run this command as that user or as root"
    )]
    NotPermitted { pid: u32 },
    #[error(
        "not allowed to signal process {pid}: it belongs to another user, run this command as that user or as root"
    )]
    ReloadNotPermitted { pid: u32 },
    #[error(
        "the status file is turned off in the configuration, so a running agent cannot be found: send the agent SIGHUP with its service manager or with kill"
    )]
    ReloadNeedsStatus,
    #[error(
        "the agent (pid {pid}) was asked to reload and did not report a result within {waited}"
    )]
    ReloadUnanswered { pid: u32, waited: String },
    #[error("the agent (pid {pid}) exited before it reported the result of the reload")]
    ExitedDuringReload { pid: u32 },
    #[error(
        "the agent (pid {pid}) did not apply the new configuration and keeps running on the previous one: {reason}"
    )]
    ReloadRejected { pid: u32, reason: String },
    #[error(
        "the agent (pid {pid}) was asked to stop and still runs after {waited}, it was not killed"
    )]
    StillRunning { pid: u32, waited: String },
    #[error("cannot signal process {pid}")]
    Signal {
        pid: u32,
        #[source]
        source: io::Error,
    },
    #[error(
        "the status file is turned off in the configuration, and sysora finds the agent again through it, so the agent would run where `sysora stop` and `sysora status` cannot see it: set `enabled = true` in [status], or run `sysora run` under a service manager"
    )]
    StartNeedsStatus,
    #[error(
        "the status file is turned off in the configuration, so a running agent cannot be found: stop it with its service manager or with kill"
    )]
    StopNeedsStatus,
    #[error(
        "cannot write the status file {}: {reason}. `sysora agent start` finds the agent again through that file, so it has to be somewhere you can write: `sysora init` sets that up for your user, or change `path` in [status]",
        .path.display()
    )]
    StatusNotWritable { path: PathBuf, reason: String },
    #[error("cannot start the agent")]
    Spawn(#[source] io::Error),
    #[error("cannot open the log {}", .path.display())]
    Log {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{}", exited_message(.status, .log, .tail))]
    Exited { status: String, log: PathBuf, tail: String },
}

fn exited_message(status: &str, log: &Path, tail: &str) -> String {
    let head = format!("the agent exited right after it started ({status})");
    if tail.is_empty() {
        return head;
    }
    let lines: Vec<String> = tail.lines().map(|line| format!("  {line}")).collect();
    format!("{head}\nthe end of {}:\n{}", log.display(), lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::ControlError;

    #[test]
    fn an_early_exit_shows_the_end_of_the_log_and_the_other_errors_say_what_to_do() {
        let exited = ControlError::Exited {
            status: "exit status: 1".to_owned(),
            log: "/var/lib/sysora/agent.log".into(),
            tail: "error: cannot open the sink\nbecause: permission denied\n".to_owned(),
        };
        assert_eq!(
            exited.to_string(),
            "the agent exited right after it started (exit status: 1)\nthe end of /var/lib/sysora/agent.log:\n  error: cannot open the sink\n  because: permission denied"
        );
        let silent = ControlError::Exited {
            status: "signal: 9".to_owned(),
            log: "/tmp/log".into(),
            tail: String::new(),
        };
        assert_eq!(silent.to_string(), "the agent exited right after it started (signal: 9)");
        assert!(ControlError::AlreadyRunning { pid: 7 }.to_string().contains("sysora stop"));
        assert!(ControlError::NotPermitted { pid: 7 }.to_string().contains("as root"));
        assert!(ControlError::StartNeedsStatus.to_string().contains("[status]"));
        assert!(ControlError::StopNeedsStatus.to_string().contains("service manager"));
        let unwritable = ControlError::StatusNotWritable {
            path: "/run/sysora/status.json".into(),
            reason: "Permission denied (os error 13)".to_owned(),
        }
        .to_string();
        assert!(unwritable.starts_with("cannot write the status file /run/sysora/status.json: "));
        assert!(unwritable.contains("Permission denied (os error 13)"));
        assert!(unwritable.contains("sysora init"));
        assert!(unwritable.contains("[status]"));
        assert!(
            ControlError::StillRunning { pid: 7, waited: "10s".to_owned() }
                .to_string()
                .contains("not killed")
        );
    }
}
