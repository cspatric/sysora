use std::io;
use std::time::Duration;

use sysora_agent::{StatusError, StatusFile};
use sysora_telemetry::Timestamp;

use crate::process::{Identity, Proc, Stat};
use crate::render;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Lookup {
    Absent,
    Stopped { ago: Duration },
    Running { pid: u32, stat: Stat },
    Dead { pid: u32 },
    Unverified { reason: String },
}

pub(crate) fn lookup(
    file: &StatusFile,
    proc: &Proc,
    now: Timestamp,
) -> Result<Lookup, StatusError> {
    let report = match file.read() {
        Ok(report) => report,
        Err(StatusError::Read { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
            return Ok(Lookup::Absent);
        }
        Err(error) => return Err(error),
    };
    if !report.running {
        return Ok(Lookup::Stopped { ago: now.duration_since(report.updated_at) });
    }
    let Some(pid) = report.pid else {
        return Ok(Lookup::Unverified {
            reason: "the status file does not name the process, it was written by an older version"
                .to_owned(),
        });
    };
    let age = now.duration_since(report.updated_at);
    let fresh = report.liveness(now).is_alive();
    Ok(match proc.identify(pid, report.started_at) {
        Identity::Agent(stat) => Lookup::Running { pid, stat },
        Identity::Absent if fresh => Lookup::Unverified {
            reason: format!(
                "no process {pid} exists here, but the status was updated {} ago, so the agent may run in another pid namespace such as a container",
                render::duration(age)
            ),
        },
        Identity::Different(reason) if fresh => {
            Lookup::Unverified { reason: format!("process {pid} cannot be the agent: {reason}") }
        }
        Identity::Absent | Identity::Different(_) => Lookup::Dead { pid },
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::time::Duration;

    use sysora_agent::{Agent, Config, ModelsConfig, StatusConfig, StatusFile, StatusReport};
    use sysora_host::HostPaths;
    use sysora_telemetry::Timestamp;

    use super::{Lookup, lookup};
    use crate::process::{Proc, Stat};

    const TICKS: u64 = 100;
    const BOOT: u64 = 1_700_000_000;
    const BEGAN: u64 = 80;
    const PID: u32 = 4_242;

    fn at(seconds_after_boot: u64) -> Timestamp {
        Timestamp::from_unix_millis((BOOT + seconds_after_boot) * 1_000)
    }

    fn written_report(dir: &Path) -> StatusReport {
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
        StatusFile::new(dir.join("status.json")).read().unwrap()
    }

    fn rewrite(dir: &Path, change: impl FnOnce(&mut StatusReport)) -> StatusFile {
        let file = StatusFile::new(dir.join("status.json"));
        let mut report = file.read().unwrap();
        change(&mut report);
        file.write(&report).unwrap();
        file
    }

    fn fake_proc(dir: &Path, name: &str, state: char) -> Proc {
        let root = dir.join("proc");
        fs::create_dir_all(root.join(PID.to_string())).unwrap();
        let ticks = BEGAN * TICKS;
        fs::write(
            root.join(PID.to_string()).join("stat"),
            format!(
                "{PID} ({name}) {state} 1 {PID} {PID} 0 -1 4194560 100 0 0 0 5 3 0 0 20 0 4 0 {ticks} 12345678 900 1 1 1\n"
            ),
        )
        .unwrap();
        fs::write(root.join(PID.to_string()).join("comm"), format!("{name}\n")).unwrap();
        fs::write(root.join("stat"), format!("btime {BOOT}\n")).unwrap();
        Proc::new(root, TICKS)
    }

    fn prepare(dir: &Path) -> StatusFile {
        written_report(dir);
        rewrite(dir, |report| {
            report.pid = Some(PID);
            report.started_at = at(BEGAN + 1);
            report.updated_at = at(BEGAN + 100);
            report.interval = Duration::from_secs(10);
        })
    }

    #[test]
    fn no_status_file_means_there_is_no_agent_to_find() {
        let dir = tempfile::tempdir().unwrap();
        let file = StatusFile::new(dir.path().join("none.json"));
        let proc = Proc::new(dir.path().join("proc"), TICKS);
        assert_eq!(lookup(&file, &proc, at(200)).unwrap(), Lookup::Absent);
    }

    #[test]
    fn a_status_that_is_not_json_is_an_error_and_not_an_absent_agent() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("status.json"), "{").unwrap();
        let file = StatusFile::new(dir.path().join("status.json"));
        let proc = Proc::new(dir.path().join("proc"), TICKS);
        assert!(lookup(&file, &proc, at(200)).is_err());
    }

    #[test]
    fn an_agent_that_wrote_a_stopped_status_is_stopped() {
        let dir = tempfile::tempdir().unwrap();
        prepare(dir.path());
        let file = rewrite(dir.path(), |report| report.running = false);
        let proc = fake_proc(dir.path(), "sysora", 'S');
        assert_eq!(
            lookup(&file, &proc, at(BEGAN + 160)).unwrap(),
            Lookup::Stopped { ago: Duration::from_secs(60) }
        );
    }

    #[test]
    fn a_fresh_status_and_the_agent_process_is_a_running_agent() {
        let dir = tempfile::tempdir().unwrap();
        let file = prepare(dir.path());
        let proc = fake_proc(dir.path(), "sysora", 'S');
        let found = lookup(&file, &proc, at(BEGAN + 105)).unwrap();
        assert_eq!(
            found,
            Lookup::Running { pid: PID, stat: Stat { state: 'S', start_ticks: BEGAN * TICKS } }
        );
    }

    #[test]
    fn a_stale_status_with_the_process_still_there_is_a_stuck_agent_and_still_found() {
        let dir = tempfile::tempdir().unwrap();
        let file = prepare(dir.path());
        let proc = fake_proc(dir.path(), "sysora", 'S');
        assert!(matches!(
            lookup(&file, &proc, at(BEGAN + 1_000)).unwrap(),
            Lookup::Running { pid: PID, .. }
        ));
    }

    #[test]
    fn a_stale_status_without_the_process_is_a_dead_agent() {
        let dir = tempfile::tempdir().unwrap();
        let file = prepare(dir.path());
        let empty = Proc::new(dir.path().join("none"), TICKS);
        assert_eq!(lookup(&file, &empty, at(BEGAN + 1_000)).unwrap(), Lookup::Dead { pid: PID });
    }

    #[test]
    fn a_stale_status_whose_pid_now_belongs_to_another_program_is_a_dead_agent() {
        let dir = tempfile::tempdir().unwrap();
        let file = prepare(dir.path());
        let proc = fake_proc(dir.path(), "postgres", 'S');
        assert_eq!(lookup(&file, &proc, at(BEGAN + 1_000)).unwrap(), Lookup::Dead { pid: PID });
    }

    #[test]
    fn a_fresh_status_whose_process_is_missing_may_be_another_pid_namespace_and_is_unverified() {
        let dir = tempfile::tempdir().unwrap();
        let file = prepare(dir.path());
        let empty = Proc::new(dir.path().join("none"), TICKS);
        let Lookup::Unverified { reason } = lookup(&file, &empty, at(BEGAN + 105)).unwrap() else {
            panic!("a fresh status was called dead");
        };
        assert!(reason.contains("pid namespace"), "{reason}");
    }

    #[test]
    fn a_fresh_status_whose_pid_is_another_program_is_unverified_and_never_signalled() {
        let dir = tempfile::tempdir().unwrap();
        let file = prepare(dir.path());
        let proc = fake_proc(dir.path(), "postgres", 'S');
        let Lookup::Unverified { reason } = lookup(&file, &proc, at(BEGAN + 105)).unwrap() else {
            panic!("a foreign process was accepted");
        };
        assert!(reason.contains("`postgres`"), "{reason}");
    }

    #[test]
    fn a_status_without_a_pid_cannot_be_checked() {
        let dir = tempfile::tempdir().unwrap();
        let file = prepare(dir.path());
        rewrite(dir.path(), |report| report.pid = None);
        let proc = fake_proc(dir.path(), "sysora", 'S');
        let Lookup::Unverified { reason } = lookup(&file, &proc, at(BEGAN + 105)).unwrap() else {
            panic!("an unnamed process was accepted");
        };
        assert!(reason.contains("older version"), "{reason}");
    }
}
