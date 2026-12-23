use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub(crate) const LOG_PATH_VARIABLE: &str = "SYSORA_AGENT_LOG";
pub(crate) const LOG_LIMIT: u64 = 16 * 1024 * 1024;
pub(crate) const LOG_KEEP: u32 = 3;
const CHECK_EVERY: Duration = Duration::from_secs(60);

pub(crate) fn numbered(path: &Path, index: u32) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{index}"));
    PathBuf::from(name)
}

pub(crate) fn make_room(path: &Path, keep: u32) -> io::Result<()> {
    for index in (1..keep).rev() {
        let older = numbered(path, index);
        if older.exists() {
            fs::rename(&older, numbered(path, index + 1))?;
        }
    }
    Ok(())
}

pub(crate) fn rotate_in_place(path: &Path, limit: u64, keep: u32) -> io::Result<bool> {
    let length = match fs::metadata(path) {
        Ok(metadata) => metadata.len(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if length <= limit {
        return Ok(false);
    }
    make_room(path, keep)?;
    fs::copy(path, numbered(path, 1))?;
    OpenOptions::new().write(true).open(path)?.set_len(0)?;
    Ok(true)
}

pub(crate) struct Housekeeping {
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Housekeeping {
    pub(crate) fn from_environment() -> Option<Self> {
        let path = std::env::var_os(LOG_PATH_VARIABLE)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())?;
        Self::start(path, LOG_LIMIT, LOG_KEEP, CHECK_EVERY)
    }

    pub(crate) fn start(path: PathBuf, limit: u64, keep: u32, period: Duration) -> Option<Self> {
        let (stop, wake) = mpsc::channel::<()>();
        let thread = thread::Builder::new()
            .name("sysora-log-rotation".to_owned())
            .spawn(move || {
                while let Err(RecvTimeoutError::Timeout) = wake.recv_timeout(period) {
                    let _ = rotate_in_place(&path, limit, keep);
                }
            })
            .ok()?;
        Some(Self { stop: Some(stop), thread: Some(thread) })
    }
}

impl Drop for Housekeeping {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::thread;
    use std::time::{Duration, Instant};

    use super::{Housekeeping, numbered, rotate_in_place};

    fn appender(path: &std::path::Path) -> fs::File {
        OpenOptions::new().create(true).append(true).open(path).unwrap()
    }

    #[test]
    fn a_log_below_the_limit_or_missing_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent.log");
        assert!(!rotate_in_place(&path, 10, 3).unwrap());
        fs::write(&path, "0123456789").unwrap();
        assert!(!rotate_in_place(&path, 10, 3).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), "0123456789");
        assert!(!numbered(&path, 1).exists());
    }

    #[test]
    fn a_large_log_is_copied_and_emptied_while_its_writer_keeps_the_same_open_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent.log");
        let mut writer = appender(&path);
        writer.write_all(b"first line\nsecond line\n").unwrap();
        assert!(rotate_in_place(&path, 5, 3).unwrap());
        assert_eq!(fs::read_to_string(numbered(&path, 1)).unwrap(), "first line\nsecond line\n");
        assert_eq!(fs::metadata(&path).unwrap().len(), 0);
        writer.write_all(b"third line\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "third line\n");
    }

    #[test]
    fn older_copies_move_up_and_only_the_newest_few_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent.log");
        let mut writer = appender(&path);
        for generation in ["one", "two", "three", "four"] {
            writer.write_all(format!("{generation} {generation}\n").as_bytes()).unwrap();
            assert!(rotate_in_place(&path, 3, 3).unwrap());
        }
        assert_eq!(fs::read_to_string(numbered(&path, 1)).unwrap(), "four four\n");
        assert_eq!(fs::read_to_string(numbered(&path, 2)).unwrap(), "three three\n");
        assert_eq!(fs::read_to_string(numbered(&path, 3)).unwrap(), "two two\n");
        assert!(!numbered(&path, 4).exists());
    }

    #[test]
    fn a_copy_keeps_the_private_mode_of_the_log() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent.log");
        fs::write(&path, "0123456789").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(rotate_in_place(&path, 5, 2).unwrap());
        let mode = fs::metadata(numbered(&path, 1)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn the_housekeeping_thread_rotates_a_log_that_grows_while_it_runs_and_stops_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent.log");
        let mut writer = appender(&path);
        let housekeeping =
            Housekeeping::start(path.clone(), 8, 2, Duration::from_millis(10)).unwrap();
        writer.write_all(b"this line is longer than the limit\n").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !numbered(&path, 1).exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(numbered(&path, 1).exists(), "the log was never rotated");
        let started = Instant::now();
        drop(housekeeping);
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
