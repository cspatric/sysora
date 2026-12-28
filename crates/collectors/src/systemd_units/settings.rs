use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub const DEFAULT_SOCKET: &str = "/run/dbus/system_bus_socket";
pub const MAX_UNITS_LIMIT: usize = 16_384;
pub const MAX_PROPERTY_UNITS_LIMIT: usize = 256;
pub const MAX_TRACKED_UNITS_LIMIT: usize = 4_096;
pub const MAX_NAMED_UNITS_LIMIT: usize = 64;
const MIN_TIMEOUT: Duration = Duration::from_millis(100);
const MAX_TIMEOUT: Duration = Duration::from_secs(10);
const MIN_FLAP_WINDOW: Duration = Duration::from_secs(60);
const MAX_FLAP_WINDOW: Duration = Duration::from_secs(24 * 3_600);

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SystemdUnitsSettings {
    pub socket: PathBuf,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub timeout: Duration,
    pub max_units: usize,
    pub max_property_units: usize,
    pub max_tracked_units: usize,
    pub flap_restarts: u32,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub flap_window: Duration,
    pub unit_names: bool,
    pub max_named_units: usize,
}

impl Default for SystemdUnitsSettings {
    fn default() -> Self {
        Self {
            socket: PathBuf::from(DEFAULT_SOCKET),
            timeout: Duration::from_secs(2),
            max_units: 4_096,
            max_property_units: 64,
            max_tracked_units: 1_024,
            flap_restarts: 3,
            flap_window: Duration::from_secs(600),
            unit_names: false,
            max_named_units: 16,
        }
    }
}

fn within(name: &str, value: usize, limit: usize) -> Result<(), String> {
    if (1..=limit).contains(&value) {
        Ok(())
    } else {
        Err(format!("{name} must be between 1 and {limit}, found {value}"))
    }
}

impl SystemdUnitsSettings {
    pub fn validate(&self) -> Result<(), String> {
        if !self.socket.is_absolute() {
            return Err("socket must be an absolute path".to_owned());
        }
        if !(MIN_TIMEOUT..=MAX_TIMEOUT).contains(&self.timeout) {
            return Err("timeout must be between 100ms and 10s".to_owned());
        }
        within("max_units", self.max_units, MAX_UNITS_LIMIT)?;
        within("max_property_units", self.max_property_units, MAX_PROPERTY_UNITS_LIMIT)?;
        within("max_tracked_units", self.max_tracked_units, MAX_TRACKED_UNITS_LIMIT)?;
        within("max_named_units", self.max_named_units, MAX_NAMED_UNITS_LIMIT)?;
        if !(2..=100).contains(&self.flap_restarts) {
            return Err("flap_restarts must be between 2 and 100".to_owned());
        }
        if !(MIN_FLAP_WINDOW..=MAX_FLAP_WINDOW).contains(&self.flap_window) {
            return Err("flap_window must be between 1m and 24h".to_owned());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::SystemdUnitsSettings;

    #[test]
    fn the_defaults_are_valid_and_the_unit_names_are_off() {
        let settings = SystemdUnitsSettings::default();
        assert_eq!(settings.validate(), Ok(()));
        assert!(!settings.unit_names);
    }

    #[test]
    fn a_table_overrides_only_the_keys_it_names_and_rejects_unknown_ones() {
        let settings: SystemdUnitsSettings = toml::from_str(
            "socket = \"/run/alt/bus\"\ntimeout = \"500ms\"\nflap_window = \"5m\"\nunit_names = true",
        )
        .unwrap();
        assert_eq!(settings.socket.to_str(), Some("/run/alt/bus"));
        assert_eq!(settings.timeout, Duration::from_millis(500));
        assert_eq!(settings.flap_window, Duration::from_secs(300));
        assert!(settings.unit_names);
        assert_eq!(settings.max_units, 4_096);
        assert!(toml::from_str::<SystemdUnitsSettings>("sockets = \"x\"").is_err());
    }

    #[test]
    fn every_bound_is_checked() {
        let base = SystemdUnitsSettings::default();
        let invalid = [
            SystemdUnitsSettings { socket: "relative".into(), ..base.clone() },
            SystemdUnitsSettings { timeout: Duration::from_millis(10), ..base.clone() },
            SystemdUnitsSettings { timeout: Duration::from_secs(60), ..base.clone() },
            SystemdUnitsSettings { max_units: 0, ..base.clone() },
            SystemdUnitsSettings { max_units: 1_000_000, ..base.clone() },
            SystemdUnitsSettings { max_property_units: 0, ..base.clone() },
            SystemdUnitsSettings { max_property_units: 257, ..base.clone() },
            SystemdUnitsSettings { max_tracked_units: 0, ..base.clone() },
            SystemdUnitsSettings { max_tracked_units: 4_097, ..base.clone() },
            SystemdUnitsSettings { max_named_units: 0, ..base.clone() },
            SystemdUnitsSettings { max_named_units: 65, ..base.clone() },
            SystemdUnitsSettings { flap_restarts: 1, ..base.clone() },
            SystemdUnitsSettings { flap_restarts: 101, ..base.clone() },
            SystemdUnitsSettings { flap_window: Duration::from_secs(5), ..base.clone() },
            SystemdUnitsSettings { flap_window: Duration::from_secs(7 * 86_400), ..base.clone() },
        ];
        for settings in invalid {
            assert!(settings.validate().is_err(), "{settings:?}");
        }
    }

    #[test]
    fn settings_round_trip_through_toml() {
        let settings = SystemdUnitsSettings::default();
        let text = toml::to_string(&settings).unwrap();
        assert_eq!(toml::from_str::<SystemdUnitsSettings>(&text).unwrap(), settings);
    }
}
