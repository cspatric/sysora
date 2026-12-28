use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const FAMILIES: usize = 8;
pub const AGGREGATES: usize = 4;
pub const MAX_TOP_K: usize = 64;
pub const MAX_FILES: usize = 32;
pub const MAX_PATH_BYTES: usize = 4_096;
pub const MAX_PID: usize = 4_194_304;
pub const MAX_READS: usize = 65_536;
pub const MAX_TRACKED: usize = 262_144;
pub const MAX_DETAIL: usize = 256;
pub const MAX_PSS: usize = 32;
pub const MAX_TABLES: usize = 1_024;
pub const MAX_TABLE_ENTRIES: usize = 65_536;
pub const MAX_SOCKETS: usize = 262_144;
pub const MIN_TIME_BUDGET: Duration = Duration::from_millis(1);
pub const MAX_TIME_BUDGET: Duration = Duration::from_secs(5);
pub const MIN_GROWTH_WINDOW: Duration = Duration::from_secs(10);
pub const MAX_GROWTH_WINDOW: Duration = Duration::from_secs(86_400);

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProcessSettings {
    pub scan: bool,
    pub every: u32,
    pub top_k: usize,
    pub max_listed: usize,
    pub max_reads: usize,
    pub max_tracked: usize,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub time_budget: Duration,
    pub detail: usize,
    pub pss: usize,
    pub descriptors: usize,
    pub max_descriptors: usize,
    pub sockets: bool,
    pub max_sockets: usize,
    pub mounts: bool,
    pub files: Vec<String>,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub growth_window: Duration,
}

impl Default for ProcessSettings {
    fn default() -> Self {
        Self {
            scan: false,
            every: 3,
            top_k: 8,
            max_listed: 200_000,
            max_reads: 4_096,
            max_tracked: 16_384,
            time_budget: Duration::from_millis(50),
            detail: 16,
            pss: 1,
            descriptors: 16,
            max_descriptors: 128,
            sockets: true,
            max_sockets: 8_192,
            mounts: true,
            files: Vec::new(),
            growth_window: Duration::from_secs(300),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ProcessSettingsProblem {
    #[error("collectors.process.{field} must be between {min} and {max}, it is {value}")]
    OutOfRange { field: &'static str, min: usize, max: usize, value: usize },
    #[error("collectors.process.time_budget must be between 1ms and 5s")]
    TimeBudget,
    #[error("collectors.process.growth_window must be between 10s and 24h")]
    GrowthWindow,
    #[error("collectors.process.files lists at most {MAX_FILES} absolute paths without NUL bytes")]
    Files,
}

fn within(
    field: &'static str,
    value: usize,
    min: usize,
    max: usize,
) -> Result<(), ProcessSettingsProblem> {
    if (min..=max).contains(&value) {
        Ok(())
    } else {
        Err(ProcessSettingsProblem::OutOfRange { field, min, max, value })
    }
}

impl ProcessSettings {
    pub fn validate(&self) -> Result<(), ProcessSettingsProblem> {
        within("every", usize::try_from(self.every).unwrap_or(usize::MAX), 1, 360)?;
        within("top_k", self.top_k, 1, MAX_TOP_K)?;
        within("max_listed", self.max_listed, 1_000, MAX_PID)?;
        within("max_reads", self.max_reads, 16, MAX_READS)?;
        within("max_tracked", self.max_tracked, 16, MAX_TRACKED)?;
        within("detail", self.detail, 0, MAX_DETAIL)?;
        within("pss", self.pss, 0, MAX_PSS)?;
        within("descriptors", self.descriptors, 0, MAX_TABLES)?;
        if self.descriptors > 0 {
            within("max_descriptors", self.max_descriptors, 1, MAX_TABLE_ENTRIES)?;
        }
        within("max_sockets", self.max_sockets, 16, MAX_SOCKETS)?;
        if self.time_budget < MIN_TIME_BUDGET || self.time_budget > MAX_TIME_BUDGET {
            return Err(ProcessSettingsProblem::TimeBudget);
        }
        if self.growth_window < MIN_GROWTH_WINDOW || self.growth_window > MAX_GROWTH_WINDOW {
            return Err(ProcessSettingsProblem::GrowthWindow);
        }
        let valid_file = |path: &String| {
            path.starts_with('/') && path.len() <= MAX_PATH_BYTES && !path.contains('\0')
        };
        if self.files.len() > MAX_FILES || !self.files.iter().all(valid_file) {
            return Err(ProcessSettingsProblem::Files);
        }
        Ok(())
    }

    pub const fn series_bound(&self) -> usize {
        FAMILIES * self.top_k + AGGREGATES
    }

    pub const fn tier_zero_reads(&self) -> usize {
        self.max_reads / 2
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{ProcessSettings, ProcessSettingsProblem};

    #[test]
    fn the_defaults_are_valid_and_the_scan_is_off() {
        let settings = ProcessSettings::default();
        assert_eq!(settings.validate(), Ok(()));
        assert!(!settings.scan);
        assert_eq!(settings.series_bound(), 8 * 8 + 4);
        assert_eq!(settings.tier_zero_reads(), 2_048);
    }

    #[test]
    fn unknown_keys_are_rejected_and_the_settings_round_trip() {
        assert!(toml::from_str::<ProcessSettings>("scna = true").is_err());
        let settings: ProcessSettings = toml::from_str(
            "scan = true\ntop_k = 4\ntime_budget = \"20ms\"\nfiles = [\"/var/log/app.log\"]",
        )
        .unwrap();
        assert!(settings.scan);
        assert_eq!(settings.top_k, 4);
        assert_eq!(settings.time_budget, Duration::from_millis(20));
        let text = toml::to_string(&settings).unwrap();
        assert_eq!(toml::from_str::<ProcessSettings>(&text).unwrap(), settings);
    }

    type Change = fn(&mut ProcessSettings);

    #[test]
    fn every_limit_is_checked_at_both_ends() {
        let cases: [(&str, Change); 12] = [
            ("every", |s| s.every = 0),
            ("every", |s| s.every = 361),
            ("top_k", |s| s.top_k = 0),
            ("top_k", |s| s.top_k = 65),
            ("max_listed", |s| s.max_listed = 10),
            ("max_reads", |s| s.max_reads = 4),
            ("max_reads", |s| s.max_reads = 70_000),
            ("max_tracked", |s| s.max_tracked = 300_000),
            ("detail", |s| s.detail = 300),
            ("pss", |s| s.pss = 33),
            ("descriptors", |s| s.descriptors = 2_000),
            ("max_sockets", |s| s.max_sockets = 1),
        ];
        for (field, change) in cases {
            let mut settings = ProcessSettings::default();
            change(&mut settings);
            match settings.validate() {
                Err(ProcessSettingsProblem::OutOfRange { field: reported, .. }) => {
                    assert_eq!(reported, field);
                }
                other => panic!("{field}: {other:?}"),
            }
        }
    }

    fn changed(change: impl FnOnce(&mut ProcessSettings)) -> ProcessSettings {
        let mut settings = ProcessSettings::default();
        change(&mut settings);
        settings
    }

    #[test]
    fn times_and_files_are_validated() {
        let zero = changed(|s| s.time_budget = Duration::ZERO);
        assert_eq!(zero.validate(), Err(ProcessSettingsProblem::TimeBudget));
        let long = changed(|s| s.time_budget = Duration::from_secs(6));
        assert_eq!(long.validate(), Err(ProcessSettingsProblem::TimeBudget));
        let window = changed(|s| s.growth_window = Duration::from_secs(1));
        assert_eq!(window.validate(), Err(ProcessSettingsProblem::GrowthWindow));
        let relative = changed(|s| s.files = vec!["relative.log".into()]);
        assert_eq!(relative.validate(), Err(ProcessSettingsProblem::Files));
        let nul = changed(|s| s.files = vec!["/a\0b".into()]);
        assert_eq!(nul.validate(), Err(ProcessSettingsProblem::Files));
        let many = changed(|s| s.files = (0..33).map(|index| format!("/f{index}")).collect());
        assert_eq!(many.validate(), Err(ProcessSettingsProblem::Files));
        let good = changed(|s| s.files = vec!["/var/log/app.log".into()]);
        assert_eq!(good.validate(), Ok(()));
    }

    #[test]
    fn descriptor_sizes_matter_only_when_descriptors_are_walked() {
        let none = changed(|s| {
            s.descriptors = 0;
            s.max_descriptors = 0;
        });
        assert_eq!(none.validate(), Ok(()));
        let some = changed(|s| {
            s.descriptors = 4;
            s.max_descriptors = 0;
        });
        assert!(some.validate().is_err());
    }
}
