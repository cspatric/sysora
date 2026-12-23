use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use sysora_agent::StatusFile;
use sysora_telemetry::Timestamp;

use super::ControlError;
use super::lookup::{Lookup, lookup};
use crate::locations::Locations;
use crate::logrotate::{LOG_KEEP, LOG_LIMIT, LOG_PATH_VARIABLE, make_room, numbered};
use crate::process::Proc;
use crate::{CliError, ConfigSource, Context, Outcome};

const READY_TIMEOUT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(100);
const TAIL_BYTES: u64 = 4096;
const TAIL_LINES: usize = 8;
const LOG_MODE: u32 = 0o600;

#[derive(Debug)]
enum Readiness {
    Ready,
    Exited(ExitStatus),
    Unconfirmed,
}

pub(crate) fn start(
    context: &Context,
    locations: &Locations,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    if !context.config.status.enabled {
        return Err(ControlError::StartNeedsStatus.into());
    }
    let file = StatusFile::new(&context.config.status.path);
    match lookup(&file, &Proc::system(), Timestamp::now())? {
        Lookup::Running { pid, .. } => return Err(ControlError::AlreadyRunning { pid }.into()),
        Lookup::Unverified { reason } => {
            return Err(ControlError::Unverified { path: file.path().to_path_buf(), reason }.into());
        }
        Lookup::Absent | Lookup::Stopped { .. } | Lookup::Dead { .. } => {}
    }
    ensure_status_writable(&file)?;
    let log = locations.agent_log();
    let (handle, offset) = open_log(&log)?;
    let mut child = spawn(context, handle, &log)?;
    let readiness = wait_until_ready(&mut child, &file).map_err(ControlError::Spawn)?;
    let pid = child.id();
    match readiness {
        Readiness::Exited(status) => {
            Err(ControlError::Exited { status: status.to_string(), tail: tail(&log, offset), log }
                .into())
        }
        Readiness::Ready => {
            writeln!(out, "Started the agent (pid {pid}).")?;
            describe(out, context, &log)?;
            Ok(Outcome::Success)
        }
        Readiness::Unconfirmed => {
            let waited = READY_TIMEOUT.as_secs();
            writeln!(
                out,
                "Started the agent (pid {pid}), but it has not reported its status after {waited}s."
            )?;
            describe(out, context, &log)?;
            Ok(Outcome::Success)
        }
    }
}

pub(crate) fn ensure_status_writable(file: &StatusFile) -> Result<(), ControlError> {
    let path = file.path();
    let refuse = |error: io::Error| ControlError::StatusNotWritable {
        path: path.to_path_buf(),
        reason: error.to_string(),
    };
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(directory).map_err(refuse)?;
    let probe = directory.join(format!(".sysora-probe-{}", std::process::id()));
    OpenOptions::new().write(true).create_new(true).open(&probe).map_err(refuse)?;
    fs::remove_file(&probe).map_err(refuse)
}

fn describe(out: &mut dyn Write, context: &Context, log: &Path) -> io::Result<()> {
    match &context.source {
        ConfigSource::File(path) => writeln!(out, "  config  {}", path.display())?,
        ConfigSource::Defaults => writeln!(out, "  config  built-in defaults")?,
    }
    writeln!(out, "  log     {}", log.display())?;
    writeln!(out, "  next    sysora status, then sysora stop when you are done")
}

fn open_log(path: &Path) -> Result<(File, u64), ControlError> {
    let failure = |source| ControlError::Log { path: path.to_path_buf(), source };
    if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(failure)?;
    }
    rotate_when_large(path, LOG_LIMIT).map_err(failure)?;
    let file =
        OpenOptions::new().create(true).append(true).mode(LOG_MODE).open(path).map_err(failure)?;
    let offset = file.metadata().map_err(failure)?.len();
    Ok((file, offset))
}

fn rotate_when_large(path: &Path, limit: u64) -> io::Result<()> {
    match fs::metadata(path) {
        Ok(metadata) if metadata.len() > limit => {
            make_room(path, LOG_KEEP)?;
            fs::rename(path, numbered(path, 1))
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn spawn(context: &Context, log: File, path: &Path) -> Result<Child, ControlError> {
    let executable = std::env::current_exe().map_err(ControlError::Spawn)?;
    let mut command = Command::new(executable);
    if let ConfigSource::File(path) = &context.source {
        command.arg("--config").arg(path);
    }
    command
        .arg("run")
        .env(LOG_PATH_VARIABLE, path)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log.try_clone().map_err(ControlError::Spawn)?))
        .stderr(Stdio::from(log))
        .process_group(0)
        .spawn()
        .map_err(ControlError::Spawn)
}

fn wait_until_ready(child: &mut Child, status: &StatusFile) -> io::Result<Readiness> {
    let deadline = Instant::now() + READY_TIMEOUT;
    loop {
        if let Some(exit) = child.try_wait()? {
            return Ok(Readiness::Exited(exit));
        }
        let reported =
            status.read().is_ok_and(|report| report.running && report.pid == Some(child.id()));
        if reported {
            return Ok(Readiness::Ready);
        }
        if Instant::now() >= deadline {
            return Ok(Readiness::Unconfirmed);
        }
        thread::sleep(POLL);
    }
}

fn tail(path: &Path, offset: u64) -> String {
    let Ok(mut file) = File::open(path) else {
        return String::new();
    };
    let length = file.metadata().map_or(0, |metadata| metadata.len());
    let from = offset.max(length.saturating_sub(TAIL_BYTES));
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(from)).is_err() || file.read_to_end(&mut bytes).is_err() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().filter(|line| !line.trim().is_empty()).collect();
    let kept = &lines[lines.len().saturating_sub(TAIL_LINES)..];
    kept.join("\n")
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use super::{ensure_status_writable, open_log, rotate_when_large, start, tail};
    use crate::control::ControlError;
    use crate::locations::Locations;
    use crate::{CliError, ConfigSource, Context};
    use sysora_agent::{Config, StatusConfig, StatusFile};

    #[test]
    fn a_turned_off_status_file_stops_the_start_before_anything_is_created() {
        let dir = tempfile::tempdir().unwrap();
        let locations = Locations::from_lookup(
            |name| (name == "HOME").then(|| dir.path().to_path_buf()),
            false,
        );
        let context = Context {
            config: Config {
                status: StatusConfig { enabled: false, ..StatusConfig::default() },
                ..Config::default()
            },
            source: ConfigSource::Defaults,
        };
        let mut out = Vec::new();
        let error = start(&context, &locations, &mut out).unwrap_err();
        assert!(matches!(error, CliError::Control(ControlError::StartNeedsStatus)), "{error}");
        assert_eq!(out, Vec::<u8>::new());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_status_file_that_cannot_be_written_is_refused_with_its_path() {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(dir.path().join("nowhere"), dir.path().join("link")).unwrap();
        let status = dir.path().join("link/status.json");
        let error = ensure_status_writable(&StatusFile::new(&status)).unwrap_err();
        assert!(
            matches!(&error, ControlError::StatusNotWritable { path, .. } if path == &status),
            "{error}"
        );
    }

    #[test]
    fn a_writable_status_directory_is_created_and_left_without_a_trace() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state/sysora");
        ensure_status_writable(&StatusFile::new(state.join("status.json"))).unwrap();
        assert!(state.is_dir());
        assert_eq!(fs::read_dir(&state).unwrap().count(), 0);
        ensure_status_writable(&StatusFile::new(state.join("status.json"))).unwrap();
        assert_eq!(fs::read_dir(&state).unwrap().count(), 0);
    }

    #[test]
    fn the_log_is_created_private_in_a_directory_that_may_not_exist_yet() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state/sysora/agent.log");
        let (_, offset) = open_log(&path).unwrap();
        assert_eq!(offset, 0);
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn an_existing_log_is_appended_to_and_the_offset_marks_where_this_run_begins() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent.log");
        fs::write(&path, "old line\n").unwrap();
        let (_, offset) = open_log(&path).unwrap();
        assert_eq!(offset, 9);
        assert_eq!(fs::read_to_string(&path).unwrap(), "old line\n");
    }

    #[test]
    fn a_log_over_the_limit_is_moved_aside_and_one_under_it_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent.log");
        fs::write(&path, vec![b'x'; 100]).unwrap();
        rotate_when_large(&path, 100).unwrap();
        assert!(path.exists());
        rotate_when_large(&path, 99).unwrap();
        assert!(!path.exists());
        assert_eq!(fs::read(dir.path().join("agent.log.1")).unwrap().len(), 100);
        rotate_when_large(&path, 99).unwrap();
        fs::write(&path, vec![b'y'; 100]).unwrap();
        rotate_when_large(&path, 99).unwrap();
        assert_eq!(fs::read(dir.path().join("agent.log.1")).unwrap(), vec![b'y'; 100]);
        assert_eq!(fs::read(dir.path().join("agent.log.2")).unwrap(), vec![b'x'; 100]);
    }

    #[test]
    fn the_tail_is_only_what_this_run_wrote_and_at_most_a_few_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent.log");
        let earlier = "stale line from a previous run\n";
        fs::write(&path, earlier).unwrap();
        let offset = u64::try_from(earlier.len()).unwrap();
        assert_eq!(tail(&path, offset), "");
        let lines: Vec<String> = (1..=12).map(|number| format!("line {number}")).collect();
        fs::write(&path, format!("{earlier}{}\n\n", lines.join("\n"))).unwrap();
        let shown = tail(&path, offset);
        assert_eq!(shown.lines().count(), 8);
        assert!(shown.starts_with("line 5"), "{shown}");
        assert!(shown.ends_with("line 12"), "{shown}");
        assert_eq!(tail(&dir.path().join("missing.log"), 0), "");
    }
}
