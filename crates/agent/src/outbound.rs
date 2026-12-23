use std::time::Instant;

use sysora_cognition::CaseFile;
use sysora_telemetry::Timestamp;

use crate::{Resource, StatusReport};

pub trait Outbound: Send {
    fn attach(&mut self, _boot_id: &str, _resource: &Resource) {}

    fn status_due(&mut self, _now: Instant) -> bool {
        false
    }

    fn status(&mut self, _report: &StatusReport, _at: Timestamp) {}

    fn case_file(&mut self, _case: &CaseFile, _at: Timestamp) {}
}
