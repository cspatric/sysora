use std::path::PathBuf;

use crate::Locations;

pub const POLICY_FILE: &str = "/etc/sysora/policy.toml";

impl Locations {
    pub fn audit_dir(&self) -> PathBuf {
        self.state_dir().join("audit")
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.state_dir().join("sessions")
    }

    pub fn executor_dir(&self) -> PathBuf {
        self.state_dir().join("executor")
    }

    pub fn policy_file(&self) -> PathBuf {
        PathBuf::from(POLICY_FILE)
    }
}
