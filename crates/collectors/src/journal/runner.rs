use std::ffi::OsString;
use std::io::{self, Read};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;

use super::entry::MAX_LINE_BYTES;

pub(crate) const STDERR_BYTES: usize = 4 * 1024;
const CHUNK_BYTES: usize = 8 * 1024;
const EXIT_POLL: Duration = Duration::from_millis(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Flow {
    Continue,
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ending {
    Exited(Option<i32>),
    Stopped,
    TimedOut,
    OutputLimit,
}

#[derive(Debug)]
pub(crate) struct Finished {
    pub(crate) ending: Ending,
    pub(crate) stderr: Vec<u8>,
    pub(crate) oversized_lines: u64,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    pub(crate) timeout: Duration,
    pub(crate) max_output_bytes: usize,
}

struct Guard(Child);

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn timespec(wait: Duration) -> Timespec {
    Timespec {
        tv_sec: wait.as_secs().try_into().unwrap_or(i64::MAX),
        tv_nsec: wait.subsec_nanos().into(),
    }
}

struct Lines {
    line: Vec<u8>,
    skipping: bool,
    oversized: u64,
}

impl Lines {
    fn feed(&mut self, bytes: &[u8], on_line: &mut impl FnMut(&[u8]) -> Flow) -> Flow {
        for piece in bytes.split_inclusive(|byte| *byte == b'\n') {
            let complete = piece.last() == Some(&b'\n');
            if self.skipping {
                self.skipping = !complete;
                continue;
            }
            if self.line.len() + piece.len() > MAX_LINE_BYTES + 1 {
                self.oversized += 1;
                self.line.clear();
                self.skipping = !complete;
                continue;
            }
            self.line.extend_from_slice(piece);
            if complete && self.emit(on_line) == Flow::Stop {
                return Flow::Stop;
            }
        }
        Flow::Continue
    }

    fn emit(&mut self, on_line: &mut impl FnMut(&[u8]) -> Flow) -> Flow {
        let mut end = self.line.len();
        while end > 0 && matches!(self.line.get(end - 1), Some(b'\n' | b'\r')) {
            end -= 1;
        }
        let flow = match self.line.get(..end) {
            Some(text) if !text.is_empty() => on_line(text),
            _ => Flow::Continue,
        };
        self.line.clear();
        flow
    }

    fn finish(&mut self, on_line: &mut impl FnMut(&[u8]) -> Flow) -> Flow {
        if self.skipping || self.line.is_empty() {
            return Flow::Continue;
        }
        self.emit(on_line)
    }
}

fn wait_for_exit(guard: &mut Guard, deadline: Instant) -> io::Result<Ending> {
    loop {
        if let Some(status) = guard.0.try_wait()? {
            return Ok(Ending::Exited(status.code()));
        }
        if Instant::now() >= deadline {
            return Ok(Ending::TimedOut);
        }
        thread::sleep(EXIT_POLL);
    }
}

fn spawn(program: &Path, arguments: &[OsString]) -> io::Result<Child> {
    let mut attempt = 0;
    loop {
        let spawned = Command::new(program)
            .args(arguments)
            .env_clear()
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        match spawned {
            Err(error) if error.kind() == io::ErrorKind::ExecutableFileBusy && attempt < 3 => {
                attempt += 1;
                thread::sleep(Duration::from_millis(5));
            }
            other => return other,
        }
    }
}

pub(crate) fn run(
    program: &Path,
    arguments: &[OsString],
    limits: Limits,
    mut on_line: impl FnMut(&[u8]) -> Flow,
) -> io::Result<Finished> {
    let deadline = Instant::now() + limits.timeout;
    let child = spawn(program, arguments)?;
    let mut guard = Guard(child);
    let (Some(mut out), Some(mut err)) = (guard.0.stdout.take(), guard.0.stderr.take()) else {
        return Err(io::Error::other("the pipes of the child are missing"));
    };
    let (mut out_open, mut err_open) = (true, true);
    let mut lines = Lines { line: Vec::new(), skipping: false, oversized: 0 };
    let mut stderr = Vec::new();
    let mut chunk = [0_u8; CHUNK_BYTES];
    let mut total = 0_usize;
    let mut ending = None;
    while ending.is_none() && (out_open || err_open) {
        let now = Instant::now();
        if now >= deadline {
            ending = Some(Ending::TimedOut);
            break;
        }
        let (out_ready, err_ready) = {
            let mut watched = Vec::with_capacity(2);
            if out_open {
                watched.push(PollFd::new(&out, PollFlags::IN));
            }
            if err_open {
                watched.push(PollFd::new(&err, PollFlags::IN));
            }
            match poll(&mut watched, Some(&timespec(deadline - now))) {
                Ok(_) => {}
                Err(Errno::INTR) => continue,
                Err(error) => return Err(io::Error::from(error)),
            }
            let ready = |index: usize| {
                watched.get(index).is_some_and(|fd| {
                    fd.revents().intersects(PollFlags::IN | PollFlags::HUP | PollFlags::ERR)
                })
            };
            if out_open { (ready(0), err_open && ready(1)) } else { (false, ready(0)) }
        };
        if out_ready {
            match out.read(&mut chunk) {
                Ok(0) => {
                    out_open = false;
                    if lines.finish(&mut on_line) == Flow::Stop {
                        ending = Some(Ending::Stopped);
                    }
                }
                Ok(read) => {
                    let allowed = limits.max_output_bytes.saturating_sub(total).min(read);
                    total += allowed;
                    if lines.feed(chunk.get(..allowed).unwrap_or_default(), &mut on_line)
                        == Flow::Stop
                    {
                        ending = Some(Ending::Stopped);
                    } else if allowed < read {
                        ending = Some(Ending::OutputLimit);
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        if err_ready {
            match err.read(&mut chunk) {
                Ok(0) => err_open = false,
                Ok(read) => {
                    let room = STDERR_BYTES.saturating_sub(stderr.len()).min(read);
                    stderr.extend_from_slice(chunk.get(..room).unwrap_or_default());
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    }
    let ending = match ending {
        Some(ending) => ending,
        None => wait_for_exit(&mut guard, deadline)?,
    };
    Ok(Finished { ending, stderr, oversized_lines: lines.oversized })
}
