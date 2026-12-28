use std::time::Duration;

use serde::{Deserialize, Serialize};

const MIN_TIMEOUT: Duration = Duration::from_millis(50);
const MAX_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_SOCKETS_LIMIT: usize = 8_388_608;

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SockDiagSettings {
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub timeout: Duration,
    pub max_sockets: usize,
}

impl Default for SockDiagSettings {
    fn default() -> Self {
        Self { timeout: Duration::from_secs(1), max_sockets: 262_144 }
    }
}

impl SockDiagSettings {
    pub fn validate(&self) -> Result<(), String> {
        if !(MIN_TIMEOUT..=MAX_TIMEOUT).contains(&self.timeout) {
            return Err("timeout must be between 50ms and 10s".to_owned());
        }
        if !(1..=MAX_SOCKETS_LIMIT).contains(&self.max_sockets) {
            return Err(format!(
                "max_sockets must be between 1 and {MAX_SOCKETS_LIMIT}, found {}",
                self.max_sockets
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::SockDiagSettings;

    #[test]
    fn the_defaults_are_valid() {
        assert_eq!(SockDiagSettings::default().validate(), Ok(()));
    }

    #[test]
    fn every_bound_is_checked() {
        let base = SockDiagSettings::default();
        let invalid = [
            SockDiagSettings { timeout: Duration::from_millis(10), ..base.clone() },
            SockDiagSettings { timeout: Duration::from_secs(60), ..base.clone() },
            SockDiagSettings { max_sockets: 0, ..base.clone() },
            SockDiagSettings { max_sockets: 8_388_609, ..base.clone() },
        ];
        for settings in invalid {
            assert!(settings.validate().is_err(), "{settings:?}");
        }
        assert_eq!(SockDiagSettings { max_sockets: 8_388_608, ..base }.validate(), Ok(()));
    }

    #[test]
    fn a_table_overrides_only_the_keys_it_names_and_rejects_unknown_ones() {
        let settings: SockDiagSettings = toml::from_str("timeout = \"250ms\"").unwrap();
        assert_eq!(settings.timeout, Duration::from_millis(250));
        assert_eq!(settings.max_sockets, 262_144);
        assert!(toml::from_str::<SockDiagSettings>("max_socket = 4").is_err());
        let text = toml::to_string(&settings).unwrap();
        assert_eq!(toml::from_str::<SockDiagSettings>(&text).unwrap(), settings);
    }
}
