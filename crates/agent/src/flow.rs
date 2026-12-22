use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::DropPolicy;

pub const MAX_SINK_QUEUE_RECORDS: usize = 16_384;
pub const MAX_SETTLE: Duration = Duration::from_secs(5);
pub const MAX_FLUSH_TIMEOUT: Duration = Duration::from_secs(60);
pub const RECORD_BYTES_ESTIMATE: u64 = 4_096;

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum FlowProblem {
    #[error("flow.sink_queue_records must be between 1 and {MAX_SINK_QUEUE_RECORDS}")]
    QueueSize,
    #[error("flow.settle must not exceed {MAX_SETTLE:?}")]
    Settle,
    #[error("flow.flush_timeout must be greater than zero and at most {MAX_FLUSH_TIMEOUT:?}")]
    FlushTimeout,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FlowConfig {
    pub sink_queue_records: usize,
    pub drop: DropPolicy,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub settle: Duration,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub flush_timeout: Duration,
}

impl Default for FlowConfig {
    fn default() -> Self {
        Self {
            sink_queue_records: 1_024,
            drop: DropPolicy::Oldest,
            settle: Duration::from_millis(250),
            flush_timeout: Duration::from_secs(2),
        }
    }
}

impl FlowConfig {
    pub fn validate(&self) -> Result<(), FlowProblem> {
        if self.sink_queue_records == 0 || self.sink_queue_records > MAX_SINK_QUEUE_RECORDS {
            return Err(FlowProblem::QueueSize);
        }
        if self.settle > MAX_SETTLE {
            return Err(FlowProblem::Settle);
        }
        if self.flush_timeout.is_zero() || self.flush_timeout > MAX_FLUSH_TIMEOUT {
            return Err(FlowProblem::FlushTimeout);
        }
        Ok(())
    }

    pub fn declared_bytes_per_sink(&self) -> u64 {
        u64::try_from(self.sink_queue_records)
            .unwrap_or(u64::MAX)
            .saturating_mul(RECORD_BYTES_ESTIMATE)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SinkFlow {
    pub name: String,
    pub depth: usize,
    pub capacity: usize,
    pub high_water: usize,
    pub enqueued: u64,
    pub delivered: u64,
    pub dropped: u64,
    pub errors: u64,
    pub abandoned: u64,
    pub last_latency_micros: Option<u64>,
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{FlowConfig, FlowProblem, MAX_SINK_QUEUE_RECORDS, RECORD_BYTES_ESTIMATE};
    use crate::DropPolicy;

    #[test]
    fn the_defaults_are_valid_and_drop_the_oldest() {
        let config = FlowConfig::default();
        assert!(config.validate().is_ok());
        assert_eq!(config.drop, DropPolicy::Oldest);
        assert_eq!(config.sink_queue_records, 1_024);
    }

    #[test]
    fn an_empty_document_yields_the_defaults() {
        let config: FlowConfig = toml::from_str("").unwrap();
        assert_eq!(config, FlowConfig::default());
    }

    #[test]
    fn every_key_can_be_set_in_toml() {
        let config: FlowConfig = toml::from_str(
            "
            sink_queue_records = 64
            drop = \"newest\"
            settle = \"0s\"
            flush_timeout = \"500ms\"
            ",
        )
        .unwrap();
        assert_eq!(config.sink_queue_records, 64);
        assert_eq!(config.drop, DropPolicy::Newest);
        assert_eq!(config.settle, Duration::ZERO);
        assert_eq!(config.flush_timeout, Duration::from_millis(500));
        assert!(config.validate().is_ok());
    }

    #[test]
    fn unknown_keys_and_unknown_policies_are_refused() {
        assert!(toml::from_str::<FlowConfig>("queue = 5").is_err());
        assert!(toml::from_str::<FlowConfig>("drop = \"random\"").is_err());
    }

    #[test]
    fn the_queue_size_is_bounded_on_both_sides() {
        for size in [0, MAX_SINK_QUEUE_RECORDS + 1] {
            let config = FlowConfig { sink_queue_records: size, ..FlowConfig::default() };
            assert_eq!(config.validate(), Err(FlowProblem::QueueSize));
        }
        let config =
            FlowConfig { sink_queue_records: MAX_SINK_QUEUE_RECORDS, ..FlowConfig::default() };
        assert!(config.validate().is_ok());
    }

    #[test]
    fn the_waits_are_bounded() {
        let settle = FlowConfig { settle: Duration::from_secs(6), ..FlowConfig::default() };
        assert_eq!(settle.validate(), Err(FlowProblem::Settle));
        let none = FlowConfig { flush_timeout: Duration::ZERO, ..FlowConfig::default() };
        assert_eq!(none.validate(), Err(FlowProblem::FlushTimeout));
        let long = FlowConfig { flush_timeout: Duration::from_secs(61), ..FlowConfig::default() };
        assert_eq!(long.validate(), Err(FlowProblem::FlushTimeout));
    }

    #[test]
    fn the_declared_memory_of_a_queue_is_its_capacity_times_the_record_estimate() {
        let config = FlowConfig { sink_queue_records: 10, ..FlowConfig::default() };
        assert_eq!(config.declared_bytes_per_sink(), 10 * RECORD_BYTES_ESTIMATE);
    }
}
