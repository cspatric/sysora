use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub const DEFAULT_EXECUTABLES: [&str; 2] = ["/usr/bin/journalctl", "/bin/journalctl"];
pub const MAX_EXECUTABLES: usize = 8;
pub const MAX_ENTRIES_LIMIT: usize = 100_000;
pub const MAX_OUTPUT_LIMIT: usize = 64 * 1024 * 1024;
pub const MIN_OUTPUT_LIMIT: usize = 4 * 1024;
pub const MAX_UNITS_LIMIT: usize = 256;
pub const MAX_MESSAGES_LIMIT: usize = 64;
pub const MAX_MESSAGE_BYTES_LIMIT: usize = 4_096;
pub const MIN_MESSAGE_BYTES: usize = 16;
pub const MAX_CAPTURE_PRIORITY: u8 = 5;
const MIN_TIMEOUT: Duration = Duration::from_millis(100);
const MAX_TIMEOUT: Duration = Duration::from_secs(30);

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct JournalSettings {
    pub executables: Vec<PathBuf>,
    pub directory: Option<PathBuf>,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub timeout: Duration,
    pub max_entries_per_round: usize,
    pub max_output_bytes: usize,
    pub unit_labels: bool,
    pub max_units: usize,
    pub capture_messages: bool,
    pub capture_max_priority: u8,
    pub max_messages_per_round: usize,
    pub message_bytes: usize,
}

impl Default for JournalSettings {
    fn default() -> Self {
        Self {
            executables: DEFAULT_EXECUTABLES.iter().map(PathBuf::from).collect(),
            directory: None,
            timeout: Duration::from_secs(3),
            max_entries_per_round: 2_000,
            max_output_bytes: 4 * 1024 * 1024,
            unit_labels: false,
            max_units: 16,
            capture_messages: false,
            capture_max_priority: 3,
            max_messages_per_round: 8,
            message_bytes: 256,
        }
    }
}

fn plain_absolute(path: &Path) -> bool {
    path.is_absolute() && !path.as_os_str().as_bytes().contains(&0)
}

fn within(name: &str, value: usize, low: usize, high: usize) -> Result<(), String> {
    if (low..=high).contains(&value) {
        Ok(())
    } else {
        Err(format!("{name} must be between {low} and {high}, found {value}"))
    }
}

impl JournalSettings {
    pub fn validate(&self) -> Result<(), String> {
        if self.executables.is_empty() || self.executables.len() > MAX_EXECUTABLES {
            return Err(format!("executables must list between 1 and {MAX_EXECUTABLES} paths"));
        }
        if let Some(bad) = self.executables.iter().find(|path| !plain_absolute(path)) {
            return Err(format!("executables must be absolute paths, found {}", bad.display()));
        }
        if let Some(directory) = &self.directory
            && !plain_absolute(directory)
        {
            return Err("directory must be an absolute path".to_owned());
        }
        if !(MIN_TIMEOUT..=MAX_TIMEOUT).contains(&self.timeout) {
            return Err("timeout must be between 100ms and 30s".to_owned());
        }
        within("max_entries_per_round", self.max_entries_per_round, 1, MAX_ENTRIES_LIMIT)?;
        within("max_output_bytes", self.max_output_bytes, MIN_OUTPUT_LIMIT, MAX_OUTPUT_LIMIT)?;
        within("max_units", self.max_units, 1, MAX_UNITS_LIMIT)?;
        within("max_messages_per_round", self.max_messages_per_round, 1, MAX_MESSAGES_LIMIT)?;
        within("message_bytes", self.message_bytes, MIN_MESSAGE_BYTES, MAX_MESSAGE_BYTES_LIMIT)?;
        if self.capture_max_priority > MAX_CAPTURE_PRIORITY {
            return Err(format!(
                "capture_max_priority must be between 0 and {MAX_CAPTURE_PRIORITY}, because the agent logs at info and would read its own lines"
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::JournalSettings;

    #[test]
    fn the_defaults_are_valid_and_capture_and_unit_labels_are_off() {
        let settings = JournalSettings::default();
        assert_eq!(settings.validate(), Ok(()));
        assert!(!settings.capture_messages);
        assert!(!settings.unit_labels);
        assert_eq!(settings.executables.len(), 2);
        assert_eq!(settings.directory, None);
    }

    #[test]
    fn a_table_overrides_only_the_keys_it_names_and_rejects_unknown_ones() {
        let settings: JournalSettings = toml::from_str(
            "executables = [\"/opt/tools/journalctl\"]\ntimeout = \"500ms\"\nunit_labels = true\ndirectory = \"/host/var/log/journal\"",
        )
        .unwrap();
        assert_eq!(settings.executables.len(), 1);
        assert_eq!(settings.timeout, Duration::from_millis(500));
        assert!(settings.unit_labels);
        assert_eq!(settings.max_entries_per_round, 2_000);
        assert_eq!(settings.validate(), Ok(()));
        assert!(toml::from_str::<JournalSettings>("executable = \"x\"").is_err());
    }

    #[test]
    fn every_bound_is_checked() {
        let base = JournalSettings::default();
        let invalid = [
            JournalSettings { executables: Vec::new(), ..base.clone() },
            JournalSettings { executables: vec!["journalctl".into()], ..base.clone() },
            JournalSettings { executables: vec!["/a\0b".into()], ..base.clone() },
            JournalSettings { executables: vec!["/bin/j".into(); 9], ..base.clone() },
            JournalSettings { directory: Some("relative".into()), ..base.clone() },
            JournalSettings { timeout: Duration::from_millis(10), ..base.clone() },
            JournalSettings { timeout: Duration::from_secs(120), ..base.clone() },
            JournalSettings { max_entries_per_round: 0, ..base.clone() },
            JournalSettings { max_entries_per_round: 100_001, ..base.clone() },
            JournalSettings { max_output_bytes: 100, ..base.clone() },
            JournalSettings { max_output_bytes: 1 << 30, ..base.clone() },
            JournalSettings { max_units: 0, ..base.clone() },
            JournalSettings { max_units: 257, ..base.clone() },
            JournalSettings { max_messages_per_round: 0, ..base.clone() },
            JournalSettings { max_messages_per_round: 65, ..base.clone() },
            JournalSettings { message_bytes: 8, ..base.clone() },
            JournalSettings { message_bytes: 5_000, ..base.clone() },
            JournalSettings { capture_max_priority: 6, ..base.clone() },
        ];
        for settings in invalid {
            assert!(settings.validate().is_err(), "{settings:?}");
        }
        assert_eq!(JournalSettings { capture_max_priority: 5, ..base }.validate(), Ok(()));
    }

    #[test]
    fn settings_round_trip_through_toml() {
        let settings = JournalSettings::default();
        let text = toml::to_string(&settings).unwrap();
        assert_eq!(toml::from_str::<JournalSettings>(&text).unwrap(), settings);
    }
}
