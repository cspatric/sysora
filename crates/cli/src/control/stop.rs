use std::io::Write;
use std::thread;
use std::time::{Duration, Instant};

use sysora_agent::StatusFile;
use sysora_telemetry::Timestamp;

use super::ControlError;
use super::lookup::{Lookup, lookup};
use crate::args::StopArgs;
use crate::process::{self, Delivery, Proc};
use crate::render;
use crate::{CliError, Context, Outcome};

const POLL: Duration = Duration::from_millis(100);

pub(crate) fn stop(
    context: &Context,
    args: &StopArgs,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    if !context.config.status.enabled {
        return Err(ControlError::StopNeedsStatus.into());
    }
    let file = StatusFile::new(&context.config.status.path);
    stop_with(&file, &Proc::system(), args.timeout, out)
}

fn stop_with(
    file: &StatusFile,
    proc: &Proc,
    timeout: Duration,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    match lookup(file, proc, Timestamp::now())? {
        Lookup::Absent => writeln!(
            out,
            "There is no status file at {}, so there is no agent to stop here.",
            file.path().display()
        )?,
        Lookup::Stopped { ago } => {
            writeln!(out, "The agent is not running, it stopped {} ago.", render::duration(ago))?;
        }
        Lookup::Dead { pid } => writeln!(
            out,
            "The agent is not running: process {pid} is gone and the status file is stale."
        )?,
        Lookup::Unverified { reason } => {
            return Err(ControlError::Unverified { path: file.path().to_path_buf(), reason }.into());
        }
        Lookup::Running { pid, stat } => {
            match process::terminate(pid).map_err(|source| ControlError::Signal { pid, source })? {
                Delivery::Denied => return Err(ControlError::NotPermitted { pid }.into()),
                Delivery::Gone => {
                    writeln!(out, "The agent (pid {pid}) had already exited.")?;
                    return Ok(Outcome::Success);
                }
                Delivery::Sent => {}
            }
            let deadline = Instant::now() + timeout;
            while !proc.has_exited(pid, stat) {
                if Instant::now() >= deadline {
                    return Err(ControlError::StillRunning {
                        pid,
                        waited: render::duration(timeout),
                    }
                    .into());
                }
                thread::sleep(POLL);
            }
            writeln!(out, "Stopped the agent (pid {pid}).")?;
        }
    }
    Ok(Outcome::Success)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use sysora_agent::{Agent, Config, ModelsConfig, StatusConfig, StatusFile};
    use sysora_host::HostPaths;
    use sysora_telemetry::Timestamp;

    use super::{stop, stop_with};
    use crate::args::StopArgs;
    use crate::control::ControlError;
    use crate::process::Proc;
    use crate::{CliError, ConfigSource, Context, Outcome};

    fn run(file: &StatusFile, proc: &Proc) -> (Result<Outcome, CliError>, String) {
        let mut out = Vec::new();
        let result = stop_with(file, proc, Duration::from_millis(200), &mut out);
        (result, String::from_utf8(out).unwrap())
    }

    fn agent_status(dir: &std::path::Path, tick_at: Timestamp) -> StatusFile {
        fs::create_dir_all(dir.join("host/proc")).unwrap();
        fs::write(
            dir.join("host/proc/meminfo"),
            "MemTotal: 1000 kB\nMemAvailable: 900 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n",
        )
        .unwrap();
        let config = Config {
            paths: HostPaths::under(dir.join("host")),
            sinks: Vec::new(),
            status: StatusConfig { enabled: true, path: dir.join("status.json") },
            models: ModelsConfig { enabled: false, ..ModelsConfig::default() },
            ..Config::default()
        };
        let mut agent = Agent::new(config).unwrap();
        agent.tick(tick_at);
        StatusFile::new(dir.join("status.json"))
    }

    #[test]
    fn without_a_status_file_there_is_nothing_to_stop() {
        let dir = tempfile::tempdir().unwrap();
        let file = StatusFile::new(dir.path().join("none.json"));
        let proc = Proc::new(dir.path().join("proc"), 100);
        let (result, text) = run(&file, &proc);
        assert_eq!(result.unwrap(), Outcome::Success);
        assert!(text.contains("no agent to stop here"), "{text}");
    }

    #[test]
    fn a_turned_off_status_file_means_that_no_agent_can_be_found_and_that_is_an_error() {
        let context = Context {
            config: Config {
                status: StatusConfig { enabled: false, ..StatusConfig::default() },
                ..Config::default()
            },
            source: ConfigSource::Defaults,
        };
        let mut out = Vec::new();
        let args = StopArgs { timeout: Duration::from_millis(200) };
        let error = stop(&context, &args, &mut out).unwrap_err();
        assert!(matches!(error, CliError::Control(ControlError::StopNeedsStatus)), "{error}");
        assert_eq!(out, Vec::<u8>::new());
    }

    #[test]
    fn a_stopped_agent_is_reported_and_is_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let file = agent_status(dir.path(), Timestamp::from_unix_millis(1_000));
        let mut report = file.read().unwrap();
        report.running = false;
        file.write(&report).unwrap();
        let proc = Proc::new(dir.path().join("proc"), 100);
        let (result, text) = run(&file, &proc);
        assert_eq!(result.unwrap(), Outcome::Success);
        assert!(text.starts_with("The agent is not running, it stopped "), "{text}");
    }

    #[test]
    fn a_dead_agent_is_reported_and_nothing_is_signalled() {
        let dir = tempfile::tempdir().unwrap();
        let file = agent_status(dir.path(), Timestamp::from_unix_millis(1_000));
        let proc = Proc::new(dir.path().join("proc"), 100);
        let (result, text) = run(&file, &proc);
        assert_eq!(result.unwrap(), Outcome::Success);
        assert!(text.contains("is gone and the status file is stale"), "{text}");
    }

    #[test]
    fn an_agent_that_cannot_be_verified_is_never_signalled() {
        let dir = tempfile::tempdir().unwrap();
        let file = agent_status(dir.path(), Timestamp::now());
        let proc = Proc::new(dir.path().join("proc"), 100);
        let (result, _) = run(&file, &proc);
        let error = result.unwrap_err().to_string();
        assert!(error.contains("cannot tell whether the agent"), "{error}");
        assert!(error.contains("pid namespace"), "{error}");
    }
}
