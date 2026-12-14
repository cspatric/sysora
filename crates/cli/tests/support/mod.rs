use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output};
use std::thread;
use std::time::{Duration, Instant};

use sysora_agent::{TraceHeader, TraceWriter};
use sysora_telemetry::{Metric, Sample, Timestamp, Unit};

pub struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    pub fn new() -> Self {
        Self { dir: tempfile::tempdir().unwrap() }
    }

    pub fn root(&self) -> &Path {
        self.dir.path()
    }

    pub fn status_path(&self) -> PathBuf {
        self.root().join("run").join("status.json")
    }

    pub fn records_path(&self) -> PathBuf {
        self.root().join("records.jsonl")
    }

    pub fn set_memory_used(&self, percent: u64) {
        let available = 1_000_000 - 1_000_000 * percent / 100;
        let proc = self.root().join("proc");
        fs::create_dir_all(&proc).unwrap();
        fs::write(
            proc.join("meminfo"),
            format!(
                "MemTotal: 1000000 kB\nMemAvailable: {available} kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n"
            ),
        )
        .unwrap();
    }

    pub fn config(&self, extra: &str) -> PathBuf {
        self.config_with_models("[models]\nenabled = false", extra)
    }

    pub fn config_with_models(&self, models: &str, extra: &str) -> PathBuf {
        let root = self.root().display();
        let text = format!(
            r#"[agent]
interval = "1s"

[paths]
root = "{root}"
proc = "{root}/proc"
sys = "{root}/sys"

{models}

[status]
path = "{root}/run/status.json"

[[sinks]]
kind = "file"
path = "{root}/records.jsonl"

[logging]
level = "warn"

{extra}
"#
        );
        let path = self.root().join("sysora.toml");
        fs::write(&path, text).unwrap();
        path
    }
}

pub fn sysora(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sysora"))
        .args(arguments)
        .env_remove("SYSORA_CONFIG")
        .output()
        .unwrap()
}

pub fn sysora_home(home: &Path, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sysora"))
        .args(arguments)
        .env_remove("SYSORA_CONFIG")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_STATE_HOME")
        .env_remove("XDG_RUNTIME_DIR")
        .env("HOME", home)
        .output()
        .unwrap()
}

pub fn sysora_at(home: &Path, config: &Path, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sysora"))
        .arg("--config")
        .arg(config)
        .args(arguments)
        .env_remove("SYSORA_CONFIG")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_STATE_HOME")
        .env_remove("XDG_RUNTIME_DIR")
        .env("HOME", home)
        .output()
        .unwrap()
}

pub fn sysora_with(config: &Path, arguments: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_sysora"));
    command.arg("--config").arg(config).args(arguments).env_remove("SYSORA_CONFIG");
    command.output().unwrap()
}

pub fn spawn_run(config: &Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_sysora"))
        .arg("--config")
        .arg(config)
        .arg("run")
        .env_remove("SYSORA_CONFIG")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap()
}

pub fn terminate(child: &Child) {
    let status = Command::new("kill").arg("-TERM").arg(child.id().to_string()).status().unwrap();
    assert!(status.success());
}

pub fn wait_until(deadline: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let started = Instant::now();
    while started.elapsed() < deadline {
        if condition() {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    condition()
}

pub fn wait_for_exit(child: &mut Child, deadline: Duration) -> Option<ExitStatus> {
    let started = Instant::now();
    while started.elapsed() < deadline {
        if let Some(status) = child.try_wait().unwrap() {
            return Some(status);
        }
        thread::sleep(Duration::from_millis(50));
    }
    child.kill().unwrap();
    None
}

pub fn has_exited(pid: u32) -> bool {
    let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return true;
    };
    let state = stat.rsplit(')').next().and_then(|rest| rest.split_whitespace().next());
    matches!(state, Some("Z" | "X" | "x"))
}

pub fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

pub fn write_trace(path: &Path, rounds: u64, used: f64) {
    let started = Timestamp::from_unix_millis(1_700_000_000_000);
    let header = TraceHeader::new(
        "0.1.0-dev",
        "boot-test",
        started,
        Duration::from_secs(10),
        BTreeMap::from([("host.name".to_owned(), "node-1".to_owned())]),
    );
    let mut writer = TraceWriter::create(path, 1 << 20, 1, header).unwrap();
    let metric = Metric::gauge("mem.used_percent", Unit::Percent);
    for round in 0..rounds {
        let at = Timestamp::from_unix_millis(1_700_000_000_000 + round * 10_000);
        writer.append(at, &[Sample::new(&metric, used, at)], &[]).unwrap();
    }
}
