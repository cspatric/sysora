use std::path::PathBuf;
use std::time::Duration;

use sysora_agent::HubConfig;
use sysora_protocol::Limits;
use sysora_redact::PrivacySettings;
use sysora_spool::SpoolConfig;

use crate::error::UplinkError;
use crate::feed::FeedSettings;

const MIB: u64 = 1024 * 1024;
const KIB: u64 = 1024;
const ENVELOPE_ALLOWANCE: u32 = 1024;
const QUEUE_MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct UplinkSettings {
    pub identity_path: PathBuf,
    pub spool: SpoolConfig,
    pub queue_max_records: usize,
    pub queue_max_bytes: usize,
    pub batch_max_records: usize,
    pub io_timeout: Duration,
    pub backoff_min: Duration,
    pub backoff_max: Duration,
    pub agent_version: String,
    pub ceiling: Limits,
    pub feed: FeedSettings,
}

impl UplinkSettings {
    #[must_use]
    pub fn from_config(config: &HubConfig, agent_version: &str) -> Self {
        Self::from_config_with(config, &PrivacySettings::default(), agent_version)
    }

    #[must_use]
    pub fn from_config_with(
        config: &HubConfig,
        privacy: &PrivacySettings,
        agent_version: &str,
    ) -> Self {
        let ceiling = Limits::default();
        let max_bytes = config.spool_max_mb.saturating_mul(MIB);
        let segment_bytes = (max_bytes / 8).clamp(128 * KIB, MIB);
        let mut spool = SpoolConfig::new(&config.spool_dir);
        spool.max_bytes = max_bytes;
        spool.max_records = config.spool_max_records;
        spool.segment_bytes = segment_bytes;
        spool.max_record_bytes = ceiling.max_record_bytes + ENVELOPE_ALLOWANCE;
        Self {
            identity_path: config.identity.clone(),
            spool,
            queue_max_records: config.queue_max_records,
            queue_max_bytes: QUEUE_MAX_BYTES,
            batch_max_records: config.batch_max_records,
            io_timeout: config.io_timeout,
            backoff_min: config.backoff_min,
            backoff_max: config.backoff_max,
            agent_version: agent_version.chars().take(sysora_protocol::MAX_VERSION_LEN).collect(),
            ceiling,
            feed: FeedSettings::from_config(
                config,
                privacy,
                usize::try_from(ceiling.max_record_bytes).unwrap_or(usize::MAX),
            ),
        }
    }

    pub fn validate(&self) -> Result<(), UplinkError> {
        self.spool.validate()?;
        self.ceiling
            .validate()
            .map_err(|error| UplinkError::Config(format!("the limits ceiling: {error}")))?;
        if self.queue_max_records == 0 || self.queue_max_bytes == 0 {
            return Err(UplinkError::Config("the queue must hold at least one record".to_owned()));
        }
        if self.batch_max_records == 0 {
            return Err(UplinkError::Config("a batch must hold at least one record".to_owned()));
        }
        if self.io_timeout.is_zero() {
            return Err(UplinkError::Config("the i/o timeout must not be zero".to_owned()));
        }
        if self.backoff_min.is_zero() || self.backoff_min > self.backoff_max {
            return Err(UplinkError::Config(
                "the backoff minimum must be positive and not above the maximum".to_owned(),
            ));
        }
        let record = u64::from(self.ceiling.max_record_bytes);
        if u64::from(self.spool.max_record_bytes) < record {
            return Err(UplinkError::Config(
                "the spool record limit must hold a record of the limits ceiling".to_owned(),
            ));
        }
        if let Some(problem) = self.feed.problem() {
            return Err(UplinkError::Config(problem.to_owned()));
        }
        Ok(())
    }

    pub(crate) fn max_record_bytes(&self) -> usize {
        usize::try_from(self.ceiling.max_record_bytes).unwrap_or(usize::MAX)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sysora_agent::HubConfig;
    use sysora_redact::PrivacySettings;

    use super::UplinkSettings;

    #[test]
    fn the_defaults_produce_valid_settings() {
        let settings = UplinkSettings::from_config(&HubConfig::default(), "0.1.0");
        assert!(settings.validate().is_ok());
        assert_eq!(settings.spool.max_bytes, 32 * 1024 * 1024);
        assert_eq!(settings.spool.segment_bytes, 1024 * 1024);
    }

    #[test]
    fn every_allowed_spool_size_yields_a_valid_spool_configuration() {
        for megabytes in [1, 2, 3, 4, 7, 8, 9, 32, 100, 4096] {
            let config = HubConfig { spool_max_mb: megabytes, ..HubConfig::default() };
            let settings = UplinkSettings::from_config(&config, "0.1.0");
            assert!(settings.validate().is_ok(), "{megabytes} MiB");
        }
    }

    #[test]
    fn invalid_settings_are_refused() {
        let base = UplinkSettings::from_config(&HubConfig::default(), "0.1.0");
        let mut broken = base.clone();
        broken.queue_max_records = 0;
        assert!(broken.validate().is_err());
        let mut broken = base.clone();
        broken.batch_max_records = 0;
        assert!(broken.validate().is_err());
        let mut broken = base.clone();
        broken.io_timeout = Duration::ZERO;
        assert!(broken.validate().is_err());
        let mut broken = base.clone();
        broken.backoff_min = Duration::from_secs(10);
        broken.backoff_max = Duration::from_secs(1);
        assert!(broken.validate().is_err());
        let mut broken = base;
        broken.spool.max_record_bytes = 10;
        assert!(broken.validate().is_err());
    }

    #[test]
    fn the_producers_are_off_unless_the_configuration_turns_them_on() {
        let settings = UplinkSettings::from_config(&HubConfig::default(), "0.1.0");
        assert!(!settings.feed.enabled());
        assert!(settings.validate().is_ok());
        let config = HubConfig {
            enabled: true,
            address: "127.0.0.1:7443".to_owned(),
            send_status: true,
            send_cases: true,
            ..HubConfig::default()
        };
        let settings = UplinkSettings::from_config(&config, "0.1.0");
        assert_eq!(settings.feed.status_period, Some(Duration::from_secs(60)));
        assert!(settings.feed.cases && settings.feed.egress_allowed);
        assert!(settings.validate().is_ok());
    }

    #[test]
    fn a_producer_for_a_destination_the_egress_policy_denies_is_refused() {
        let config = HubConfig {
            enabled: true,
            address: "hub.example.com:7443".to_owned(),
            send_cases: true,
            ..HubConfig::default()
        };
        let denied = UplinkSettings::from_config(&config, "0.1.0");
        assert!(!denied.feed.egress_allowed);
        assert!(denied.validate().is_err());
        let privacy = PrivacySettings {
            allowed_destinations: vec!["hub.example.com".to_owned()],
            ..PrivacySettings::default()
        };
        let allowed = UplinkSettings::from_config_with(&config, &privacy, "0.1.0");
        assert!(allowed.validate().is_ok());
    }

    #[test]
    fn the_version_is_cut_to_the_protocol_limit() {
        let long = "9".repeat(200);
        let settings = UplinkSettings::from_config(&HubConfig::default(), &long);
        assert_eq!(settings.agent_version.len(), 64);
    }
}
