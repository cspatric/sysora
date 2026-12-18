#![allow(dead_code)]

pub mod observers;
pub mod pack;

use std::fs;
use std::path::Path;

use sysora_agent::{Config, ModelsConfig, StatusConfig};
use sysora_host::HostPaths;
use sysora_telemetry::Timestamp;

const TOTAL_KIB: u64 = 1_000_000;

pub struct FakeHost {
    dir: tempfile::TempDir,
}

impl FakeHost {
    pub fn new() -> Self {
        Self { dir: tempfile::tempdir().unwrap() }
    }

    pub fn root(&self) -> &Path {
        self.dir.path()
    }

    pub fn write(&self, relative: &str, content: &str) {
        let path = self.root().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    pub fn set_memory_used(&self, percent: u64) {
        let available = TOTAL_KIB - TOTAL_KIB * percent / 100;
        self.write(
            "proc/meminfo",
            &format!(
                "MemTotal: {TOTAL_KIB} kB\nMemAvailable: {available} kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n"
            ),
        );
    }

    pub fn set_usage(&self, cpu_ticks: u64, rss_bytes: u64) {
        let page = u64::try_from(rustix::param::page_size()).unwrap();
        self.write(
            "proc/self/stat",
            &format!("1 (sysora) S 0 0 0 0 0 0 0 0 0 0 {cpu_ticks} 0 0 0 0 0 0 0 0 0 0 0\n"),
        );
        self.write("proc/self/statm", &format!("100 {} 0 0 0 0 0\n", rss_bytes / page));
    }

    pub fn config(&self) -> Config {
        Config {
            paths: HostPaths::under(self.root()),
            sinks: Vec::new(),
            status: StatusConfig { enabled: false, ..StatusConfig::default() },
            models: ModelsConfig { enabled: false, ..ModelsConfig::default() },
            ..Config::default()
        }
    }
}

pub fn net_dev(rx_bytes: u64, tx_bytes: u64) -> String {
    format!(
        "Inter-|   Receive |  Transmit\n face |bytes packets errs drop fifo frame compressed multicast|bytes packets errs drop fifo colls carrier compressed\n  eth0: {rx_bytes} 10 0 0 0 0 0 0 {tx_bytes} 10 0 0 0 0 0 0\n"
    )
}

pub fn at(round: u64) -> Timestamp {
    Timestamp::from_unix_millis(1_700_000_000_000 + round * 10_000)
}
