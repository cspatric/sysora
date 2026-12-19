use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use nix::sys::resource::{UsageWho, getrusage};
use rustix::process::{Pid, Signal, kill_process_group};

use crate::result::{Captured, ExitState, Usage};

const DRAIN_GRACE: Duration = Duration::from_millis(1500);
const POLL: Duration = Duration::from_millis(5);

pub(crate) struct Spec {
    pub wall: Duration,
    pub max_output: usize,
    pub stdin: Option<Vec<u8>>,
}

pub(crate) struct Finished {
    pub exit: ExitState,
    pub duration: Duration,
    pub stdout: Captured,
    pub stderr: Captured,
    pub usage: Usage,
}

struct Collector {
    head: Vec<u8>,
    tail: VecDeque<u8>,
    head_cap: usize,
    tail_cap: usize,
    total: u64,
}

impl Collector {
    fn new(limit: usize) -> Self {
        let head_cap = limit - limit / 3;
        Self {
            head: Vec::new(),
            tail: VecDeque::new(),
            head_cap,
            tail_cap: limit - head_cap,
            total: 0,
        }
    }

    fn push(&mut self, chunk: &[u8]) {
        self.total += chunk.len() as u64;
        let room = self.head_cap.saturating_sub(self.head.len()).min(chunk.len());
        self.head.extend_from_slice(&chunk[..room]);
        self.tail.extend(&chunk[room..]);
        let excess = self.tail.len().saturating_sub(self.tail_cap);
        self.tail.drain(..excess);
    }

    fn finish(&self) -> Captured {
        let kept = (self.head.len() + self.tail.len()) as u64;
        let mut bytes = self.head.clone();
        let truncated = self.total > kept;
        if truncated {
            let omitted = self.total - kept;
            bytes.extend_from_slice(format!("\n[... {omitted} bytes omitted ...]\n").as_bytes());
        }
        bytes.extend(self.tail.iter());
        Captured {
            text: String::from_utf8_lossy(&bytes).into_owned(),
            truncated,
            total_bytes: self.total,
        }
    }
}

fn start_reader(
    mut stream: impl Read + Send + 'static,
    collector: &Arc<Mutex<Collector>>,
) -> mpsc::Receiver<()> {
    let (sender, receiver) = mpsc::channel();
    let target = Arc::clone(collector);
    thread::spawn(move || {
        let mut buffer = [0_u8; 16 * 1024];
        while let Ok(count) = stream.read(&mut buffer) {
            if count == 0 {
                break;
            }
            if let Ok(mut guard) = target.lock() {
                guard.push(&buffer[..count]);
            }
        }
        let _ = sender.send(());
    });
    receiver
}

fn snapshot(collector: &Arc<Mutex<Collector>>) -> Captured {
    collector.lock().map(|guard| guard.finish()).unwrap_or_default()
}

fn millis(seconds: i64, micros: i64) -> u64 {
    u64::try_from(seconds).unwrap_or(0) * 1000 + u64::try_from(micros).unwrap_or(0) / 1000
}

fn children_usage() -> Usage {
    match getrusage(UsageWho::RUSAGE_CHILDREN) {
        Ok(usage) => Usage {
            user_cpu_ms: millis(usage.user_time().tv_sec(), usage.user_time().tv_usec()),
            system_cpu_ms: millis(usage.system_time().tv_sec(), usage.system_time().tv_usec()),
            max_rss_kib: u64::try_from(usage.max_rss()).unwrap_or(0),
        },
        Err(_) => Usage::default(),
    }
}

pub(crate) fn kill_group(pid: u32) {
    if let Some(pid) = i32::try_from(pid).ok().and_then(Pid::from_raw) {
        let _ = kill_process_group(pid, Signal::KILL);
    }
}

pub(crate) fn run(command: &mut Command, spec: &Spec) -> Finished {
    let started = Instant::now();
    command
        .stdin(if spec.stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return Finished {
                exit: ExitState::SpawnFailed { message: error.to_string() },
                duration: started.elapsed(),
                stdout: Captured::default(),
                stderr: Captured::default(),
                usage: Usage::default(),
            };
        }
    };
    let pid = child.id();
    if let (Some(mut input), Some(bytes)) = (child.stdin.take(), spec.stdin.clone()) {
        thread::spawn(move || {
            let _ = input.write_all(&bytes);
        });
    }
    let out = Arc::new(Mutex::new(Collector::new(spec.max_output)));
    let err = Arc::new(Mutex::new(Collector::new(spec.max_output)));
    let out_done = child.stdout.take().map(|stream| start_reader(stream, &out));
    let err_done = child.stderr.take().map(|stream| start_reader(stream, &err));
    let deadline = started + spec.wall;
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() >= deadline => {
                timed_out = true;
                kill_group(pid);
                let _ = child.kill();
                break child.wait().ok();
            }
            Ok(None) => thread::sleep(POLL),
            Err(_) => break None,
        }
    };
    kill_group(pid);
    let grace = Instant::now() + DRAIN_GRACE;
    for receiver in [out_done, err_done].into_iter().flatten() {
        let _ = receiver.recv_timeout(grace.saturating_duration_since(Instant::now()));
    }
    let exit = match status {
        _ if timed_out => ExitState::TimedOut,
        Some(status) => match (status.code(), status.signal()) {
            (Some(code), _) => ExitState::Exited { code },
            (None, Some(signal)) => ExitState::Signaled { signal },
            (None, None) => ExitState::Signaled { signal: 0 },
        },
        None => ExitState::SpawnFailed { message: "waiting for the command failed".to_owned() },
    };
    Finished {
        exit,
        duration: started.elapsed(),
        stdout: snapshot(&out),
        stderr: snapshot(&err),
        usage: children_usage(),
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::{Collector, Spec, run};
    use crate::result::ExitState;

    fn spec(wall: u64, max_output: usize) -> Spec {
        Spec { wall: Duration::from_secs(wall), max_output, stdin: None }
    }

    #[test]
    fn collector_keeps_head_and_tail_and_marks_the_gap() {
        let mut collector = Collector::new(30);
        for chunk in [b"0123456789".as_slice(), b"abcdefghij", b"ABCDEFGHIJ", b"klmnopqrst"] {
            collector.push(chunk);
        }
        let captured = collector.finish();
        assert!(captured.truncated);
        assert_eq!(captured.total_bytes, 40);
        assert!(captured.text.starts_with("0123456789abcdefghij"));
        assert!(captured.text.ends_with("klmnopqrst"));
        assert!(captured.text.contains("[... 10 bytes omitted ...]"));
        let mut small = Collector::new(30);
        small.push(b"short");
        let captured = small.finish();
        assert!(!captured.truncated);
        assert_eq!(captured.text, "short");
    }

    #[test]
    fn exit_codes_signals_and_output_are_reported() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "echo out; echo err >&2; exit 3"]);
        let finished = run(&mut command, &spec(10, 1024));
        assert_eq!(finished.exit, ExitState::Exited { code: 3 });
        assert_eq!(finished.stdout.text, "out\n");
        assert_eq!(finished.stderr.text, "err\n");
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "kill -TERM $$"]);
        assert_eq!(run(&mut command, &spec(10, 1024)).exit, ExitState::Signaled { signal: 15 });
        let mut command = Command::new("/nonexistent/program");
        assert!(matches!(run(&mut command, &spec(10, 1024)).exit, ExitState::SpawnFailed { .. }));
    }

    #[test]
    fn large_output_is_truncated_and_a_hang_is_killed_with_its_group() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "head -c 200000 /dev/zero | tr '\\0' x"]);
        let finished = run(&mut command, &spec(10, 4096));
        assert!(finished.stdout.truncated);
        assert_eq!(finished.stdout.total_bytes, 200_000);
        assert!(finished.stdout.text.len() < 4300);
        let started = Instant::now();
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "sleep 30 & sleep 30"]);
        let finished =
            run(&mut command, &Spec { wall: Duration::from_millis(300), ..spec(1, 1024) });
        assert_eq!(finished.exit, ExitState::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
