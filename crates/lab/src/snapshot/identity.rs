use std::env;
use std::fs;

use sysora_host::HostPaths;

const MINIMUM_NAME_LENGTH: usize = 3;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Identity {
    pub hostname: String,
    pub machine_id: String,
    pub user: String,
    pub home: String,
}

impl Identity {
    pub fn of_this_host(paths: &HostPaths) -> Self {
        let read = |path: std::path::PathBuf| {
            fs::read_to_string(path).map(|text| text.trim().to_owned()).unwrap_or_default()
        };
        Self {
            hostname: read(paths.proc_path("sys/kernel/hostname")),
            machine_id: read(paths.host_path("/etc/machine-id")),
            user: env::var("USER").unwrap_or_default(),
            home: env::var("HOME").unwrap_or_default(),
        }
    }

    pub fn secrets(&self) -> Vec<(&'static str, &str)> {
        [
            ("host name", self.hostname.as_str()),
            ("machine id", self.machine_id.as_str()),
            ("user name", self.user.as_str()),
            ("home directory", self.home.as_str()),
        ]
        .into_iter()
        .filter(|(_, value)| value.len() >= MINIMUM_NAME_LENGTH && *value != "/")
        .collect()
    }
}
