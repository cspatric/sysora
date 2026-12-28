use std::io::{self, Write};
use std::thread;
use std::time::{Duration, Instant};

use sysora_agent::{Reload, ReloadOutcome, StatusFile};
use sysora_telemetry::Timestamp;

use super::ControlError;
use super::lookup::{Lookup, lookup};
use crate::args::ReloadArgs;
use crate::process::{self, Delivery, Proc};
use crate::render;
use crate::{CliError, Context, Outcome};

const POLL: Duration = Duration::from_millis(50);

pub(crate) fn reload(
    context: &Context,
    args: &ReloadArgs,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    if !context.config.status.enabled {
        return Err(ControlError::ReloadNeedsStatus.into());
    }
    let file = StatusFile::new(&context.config.status.path);
    reload_with(&file, &Proc::system(), &process::hang_up, args.timeout, out)
}

fn reload_with(
    file: &StatusFile,
    proc: &Proc,
    signal: &dyn Fn(u32) -> io::Result<Delivery>,
    timeout: Duration,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    match lookup(file, proc, Timestamp::now())? {
        Lookup::Absent => {
            writeln!(
                out,
                "There is no status file at {}, so there is no agent to reload here.",
                file.path().display()
            )?;
            Ok(Outcome::Failure)
        }
        Lookup::Stopped { ago } => {
            writeln!(
                out,
                "The agent is not running, it stopped {} ago, so there is nothing to reload.",
                render::duration(ago)
            )?;
            Ok(Outcome::Failure)
        }
        Lookup::Dead { pid } => {
            writeln!(
                out,
                "The agent is not running: process {pid} is gone and the status file is stale."
            )?;
            Ok(Outcome::Failure)
        }
        Lookup::Unverified { reason } => {
            Err(ControlError::Unverified { path: file.path().to_path_buf(), reason }.into())
        }
        Lookup::Running { pid, stat } => {
            let before = attempts(file)?;
            match signal(pid).map_err(|source| ControlError::Signal { pid, source })? {
                Delivery::Denied => return Err(ControlError::ReloadNotPermitted { pid }.into()),
                Delivery::Gone => {
                    writeln!(out, "The agent (pid {pid}) had already exited.")?;
                    return Ok(Outcome::Failure);
                }
                Delivery::Sent => {}
            }
            let deadline = Instant::now() + timeout;
            loop {
                if let Some(answer) = answer(file, before) {
                    return report(pid, &answer, out);
                }
                if proc.has_exited(pid, stat) {
                    return Err(ControlError::ExitedDuringReload { pid }.into());
                }
                if Instant::now() >= deadline {
                    return Err(ControlError::ReloadUnanswered {
                        pid,
                        waited: render::duration(timeout),
                    }
                    .into());
                }
                thread::sleep(POLL);
            }
        }
    }
}

fn attempts(file: &StatusFile) -> Result<u64, CliError> {
    Ok(file.read()?.reload.map_or(0, |status| status.attempts))
}

fn answer(file: &StatusFile, before: u64) -> Option<Reload> {
    let report = file.read().ok()?;
    report.reload.filter(|status| status.attempts > before).and_then(|status| status.last)
}

fn report(pid: u32, reload: &Reload, out: &mut dyn Write) -> Result<Outcome, CliError> {
    match reload.outcome {
        ReloadOutcome::Rejected => {
            let reason = reload.error.clone().unwrap_or_else(|| "no reason was given".to_owned());
            return Err(ControlError::ReloadRejected { pid, reason }.into());
        }
        ReloadOutcome::Applied => writeln!(
            out,
            "Reloaded the configuration of the agent (pid {pid}). Applied: {}.",
            reload.applied.join(", ")
        )?,
        ReloadOutcome::Unchanged => writeln!(
            out,
            "The agent (pid {pid}) already runs this configuration, nothing was applied."
        )?,
    }
    if !reload.restart_required.is_empty() {
        writeln!(
            out,
            "These sections changed and need a restart to take effect: {}.",
            reload.restart_required.join(", ")
        )?;
    }
    Ok(Outcome::Success)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::fs;
    use std::io;
    use std::path::Path;
    use std::time::Duration;

    use sysora_agent::{
        Agent, Config, ModelsConfig, Reload, ReloadOutcome, ReloadStatus, StatusConfig, StatusFile,
    };
    use sysora_host::HostPaths;
    use sysora_telemetry::Timestamp;

    use super::{reload, reload_with};
    use crate::args::ReloadArgs;
    use crate::control::ControlError;
    use crate::process::{Delivery, Proc};
    use crate::{CliError, ConfigSource, Context, Outcome};

    const TICKS: u64 = 100;
    const BOOT: u64 = 1_700_000_000;
    const BEGAN: u64 = 80;
    const PID: u32 = 4_242;

    fn at(seconds_after_boot: u64) -> Timestamp {
        Timestamp::from_unix_millis((BOOT + seconds_after_boot) * 1_000)
    }

    fn status_of_an_agent(dir: &Path) -> StatusFile {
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
        agent.tick(at(BEGAN + 1));
        let file = StatusFile::new(dir.join("status.json"));
        let mut report = file.read().unwrap();
        report.pid = Some(PID);
        report.started_at = at(BEGAN + 1);
        report.updated_at = at(BEGAN + 100);
        file.write(&report).unwrap();
        file
    }

    fn fake_proc(dir: &Path, name: &str) -> Proc {
        let root = dir.join("proc");
        fs::create_dir_all(root.join(PID.to_string())).unwrap();
        let ticks = BEGAN * TICKS;
        fs::write(
            root.join(PID.to_string()).join("stat"),
            format!(
                "{PID} ({name}) S 1 {PID} {PID} 0 -1 4194560 100 0 0 0 5 3 0 0 20 0 4 0 {ticks} 12345678 900 1 1 1\n"
            ),
        )
        .unwrap();
        fs::write(root.join(PID.to_string()).join("comm"), format!("{name}\n")).unwrap();
        fs::write(root.join("stat"), format!("btime {BOOT}\n")).unwrap();
        Proc::new(root, TICKS)
    }

    fn answering(file: &StatusFile, last: Reload, attempts: u64) {
        let mut report = file.read().unwrap();
        report.reload = Some(ReloadStatus { attempts, failures: 0, last: Some(last) });
        file.write(&report).unwrap();
    }

    fn outcome(
        kind: ReloadOutcome,
        applied: &[&str],
        restart: &[&str],
        error: Option<&str>,
    ) -> Reload {
        Reload {
            at: at(BEGAN + 120),
            outcome: kind,
            applied: applied.iter().map(|section| (*section).to_owned()).collect(),
            restart_required: restart.iter().map(|section| (*section).to_owned()).collect(),
            error: error.map(str::to_owned),
        }
    }

    fn run(
        file: &StatusFile,
        proc: &Proc,
        signal: &dyn Fn(u32) -> io::Result<Delivery>,
    ) -> (Result<Outcome, CliError>, String) {
        let mut out = Vec::new();
        let result = reload_with(file, proc, signal, Duration::from_millis(300), &mut out);
        (result, String::from_utf8(out).unwrap())
    }

    fn never(_: u32) -> io::Result<Delivery> {
        Err(io::Error::other("nothing may be signalled in this case"))
    }

    #[test]
    fn without_a_status_file_there_is_no_agent_and_the_command_fails() {
        let dir = tempfile::tempdir().unwrap();
        let file = StatusFile::new(dir.path().join("none.json"));
        let proc = Proc::new(dir.path().join("proc"), TICKS);
        let (result, text) = run(&file, &proc, &never);
        assert_eq!(result.unwrap(), Outcome::Failure);
        assert!(text.contains("no agent to reload here"), "{text}");
    }

    #[test]
    fn a_stopped_agent_is_not_signalled_and_the_command_fails() {
        let dir = tempfile::tempdir().unwrap();
        let file = status_of_an_agent(dir.path());
        let mut report = file.read().unwrap();
        report.running = false;
        file.write(&report).unwrap();
        let proc = fake_proc(dir.path(), "sysora");
        let (result, text) = run(&file, &proc, &never);
        assert_eq!(result.unwrap(), Outcome::Failure);
        assert!(text.contains("nothing to reload"), "{text}");
    }

    #[test]
    fn a_dead_agent_is_not_signalled_and_the_command_fails() {
        let dir = tempfile::tempdir().unwrap();
        let file = status_of_an_agent(dir.path());
        let proc = Proc::new(dir.path().join("proc"), TICKS);
        let (result, text) = run(&file, &proc, &never);
        assert_eq!(result.unwrap(), Outcome::Failure);
        assert!(text.contains("is gone and the status file is stale"), "{text}");
    }

    #[test]
    fn a_process_that_is_not_the_agent_is_never_signalled() {
        let dir = tempfile::tempdir().unwrap();
        let file = status_of_an_agent(dir.path());
        let mut report = file.read().unwrap();
        report.updated_at = Timestamp::now();
        file.write(&report).unwrap();
        let proc = fake_proc(dir.path(), "postgres");
        let (result, _) = run(&file, &proc, &never);
        let error = result.unwrap_err().to_string();
        assert!(error.contains("cannot tell whether the agent"), "{error}");
        assert!(error.contains("postgres"), "{error}");
    }

    #[test]
    fn an_agent_that_applied_the_reload_is_reported_with_the_sections_and_the_restart_note() {
        let dir = tempfile::tempdir().unwrap();
        let file = status_of_an_agent(dir.path());
        let proc = fake_proc(dir.path(), "sysora");
        let sent = Cell::new(None);
        let signal = |pid: u32| {
            sent.set(Some(pid));
            answering(
                &file,
                outcome(ReloadOutcome::Applied, &["schedule", "budget"], &["store"], None),
                1,
            );
            Ok(Delivery::Sent)
        };
        let (result, text) = run(&file, &proc, &signal);
        assert_eq!(result.unwrap(), Outcome::Success);
        assert_eq!(sent.get(), Some(PID));
        assert!(text.contains("Applied: schedule, budget."), "{text}");
        assert!(text.contains("need a restart to take effect: store."), "{text}");
    }

    #[test]
    fn a_configuration_that_holds_nothing_new_is_reported_as_unchanged_and_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let file = status_of_an_agent(dir.path());
        let proc = fake_proc(dir.path(), "sysora");
        let signal = |_: u32| {
            answering(&file, outcome(ReloadOutcome::Unchanged, &[], &[], None), 1);
            Ok(Delivery::Sent)
        };
        let (result, text) = run(&file, &proc, &signal);
        assert_eq!(result.unwrap(), Outcome::Success);
        assert!(text.contains("already runs this configuration"), "{text}");
    }

    #[test]
    fn a_rejection_fails_with_the_reason_the_agent_gave() {
        let dir = tempfile::tempdir().unwrap();
        let file = status_of_an_agent(dir.path());
        let proc = fake_proc(dir.path(), "sysora");
        let signal = |_: u32| {
            answering(
                &file,
                outcome(ReloadOutcome::Rejected, &[], &[], Some("unknown field `agnet`")),
                1,
            );
            Ok(Delivery::Sent)
        };
        let (result, text) = run(&file, &proc, &signal);
        let error = result.unwrap_err();
        assert!(matches!(error, CliError::Control(ControlError::ReloadRejected { .. })), "{error}");
        assert!(error.to_string().contains("unknown field `agnet`"), "{error}");
        assert!(error.to_string().contains("previous one"), "{error}");
        assert_eq!(text, "");
    }

    #[test]
    fn an_answer_from_an_earlier_reload_is_not_taken_for_this_one() {
        let dir = tempfile::tempdir().unwrap();
        let file = status_of_an_agent(dir.path());
        answering(&file, outcome(ReloadOutcome::Applied, &["budget"], &[], None), 4);
        let proc = fake_proc(dir.path(), "sysora");
        let signal = |_: u32| Ok(Delivery::Sent);
        let (result, _) = run(&file, &proc, &signal);
        let error = result.unwrap_err();
        assert!(
            matches!(error, CliError::Control(ControlError::ReloadUnanswered { .. })),
            "{error}"
        );
    }

    #[test]
    fn an_agent_that_exits_before_it_answers_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let file = status_of_an_agent(dir.path());
        let proc = fake_proc(dir.path(), "sysora");
        let signal = |_: u32| {
            fs::write(
                dir.path().join("proc").join(PID.to_string()).join("stat"),
                format!("{PID} (sysora) Z 1 {PID} {PID} 0 -1 4194560 100 0 0 0 5 3 0 0 20 0 4 0 8000 12345678 900 1 1 1\n"),
            )
            .unwrap();
            Ok(Delivery::Sent)
        };
        let (result, _) = run(&file, &proc, &signal);
        let error = result.unwrap_err();
        assert!(
            matches!(error, CliError::Control(ControlError::ExitedDuringReload { .. })),
            "{error}"
        );
    }

    #[test]
    fn a_process_of_another_user_is_reported_and_a_vanished_one_is_not_an_error_of_the_signal() {
        let dir = tempfile::tempdir().unwrap();
        let file = status_of_an_agent(dir.path());
        let proc = fake_proc(dir.path(), "sysora");
        let (denied, _) = run(&file, &proc, &|_| Ok(Delivery::Denied));
        assert!(matches!(
            denied.unwrap_err(),
            CliError::Control(ControlError::ReloadNotPermitted { pid: PID })
        ));
        let (gone, text) = run(&file, &proc, &|_| Ok(Delivery::Gone));
        assert_eq!(gone.unwrap(), Outcome::Failure);
        assert!(text.contains("had already exited"), "{text}");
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
        let args = ReloadArgs { timeout: Duration::from_millis(100) };
        let error = reload(&context, &args, &mut out).unwrap_err();
        assert!(matches!(error, CliError::Control(ControlError::ReloadNeedsStatus)), "{error}");
        assert_eq!(out, Vec::<u8>::new());
    }
}
