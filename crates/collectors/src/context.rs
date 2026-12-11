use sysora_host::HostPaths;
use sysora_telemetry::{Sample, Timestamp};

use crate::CollectError;

#[derive(Clone, Copy, Debug)]
pub struct CollectContext<'a> {
    pub paths: &'a HostPaths,
    pub at: Timestamp,
}

pub trait Collector: Send {
    fn name(&self) -> &'static str;

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError>;
}
