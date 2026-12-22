use std::path::PathBuf;
use std::time::Duration;

use rustix::time::{ClockId, clock_gettime};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub trait CpuClock {
    fn now(&self) -> Duration;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ThreadCpu;

impl CpuClock for ThreadCpu {
    fn now(&self) -> Duration {
        let spec = clock_gettime(ClockId::ThreadCPUTime);
        Duration::new(
            u64::try_from(spec.tv_sec).unwrap_or(0),
            u32::try_from(spec.tv_nsec).unwrap_or(0),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Budgets {
    pub probe: Duration,
    pub cpu: Duration,
    pub wall: Duration,
    pub core_share: f64,
    pub max_probes: usize,
}

impl Default for Budgets {
    fn default() -> Self {
        Self {
            probe: Duration::from_millis(250),
            cpu: Duration::from_secs(2),
            wall: Duration::from_secs(60),
            core_share: 0.10,
            max_probes: 32,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum SettingsProblem {
    #[error("investigation.{0} is out of range")]
    OutOfRange(&'static str),
    #[error("investigation.log_files lists at most 16 absolute paths without NUL bytes")]
    LogFiles,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct InvestigationSettings {
    pub enabled: bool,
    pub max_concurrent: usize,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub probe_budget: Duration,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub cpu_budget: Duration,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub wall_budget: Duration,
    pub core_share: f64,
    pub max_probes: usize,
    pub allow_sensitive: bool,
    pub log_files: Vec<String>,
    pub cases_dir: PathBuf,
    pub max_cases: usize,
}

impl Default for InvestigationSettings {
    fn default() -> Self {
        let budgets = Budgets::default();
        Self {
            enabled: false,
            max_concurrent: 2,
            probe_budget: budgets.probe,
            cpu_budget: budgets.cpu,
            wall_budget: budgets.wall,
            core_share: budgets.core_share,
            max_probes: budgets.max_probes,
            allow_sensitive: false,
            log_files: Vec::new(),
            cases_dir: PathBuf::from("/var/lib/sysora/cases"),
            max_cases: 50,
        }
    }
}

impl InvestigationSettings {
    pub fn validate(&self) -> Result<(), SettingsProblem> {
        let ms = |d: Duration| d.as_millis();
        let checks = [
            ("max_concurrent", (1..=2).contains(&self.max_concurrent)),
            ("probe_budget", (1..=250).contains(&ms(self.probe_budget))),
            ("cpu_budget", (10..=2_000).contains(&ms(self.cpu_budget))),
            ("wall_budget", (1_000..=60_000).contains(&ms(self.wall_budget))),
            ("core_share", self.core_share > 0.0 && self.core_share <= 0.10),
            ("max_probes", (1..=64).contains(&self.max_probes)),
            ("max_cases", (1..=500).contains(&self.max_cases)),
            ("cases_dir", self.cases_dir.is_absolute()),
        ];
        if let Some((field, _)) = checks.iter().find(|(_, ok)| !ok) {
            return Err(SettingsProblem::OutOfRange(field));
        }
        let sound =
            |path: &String| path.starts_with('/') && !path.contains('\0') && path.len() <= 4_096;
        if self.log_files.len() > 16 || !self.log_files.iter().all(sound) {
            return Err(SettingsProblem::LogFiles);
        }
        Ok(())
    }

    pub const fn budgets(&self) -> Budgets {
        Budgets {
            probe: self.probe_budget,
            cpu: self.cpu_budget,
            wall: self.wall_budget,
            core_share: self.core_share,
            max_probes: self.max_probes,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{CpuClock, InvestigationSettings, SettingsProblem, ThreadCpu};

    #[test]
    fn the_defaults_are_off_valid_and_inside_the_stated_ceilings() {
        let settings = InvestigationSettings::default();
        assert!(!settings.enabled);
        assert_eq!(settings.validate(), Ok(()));
        let budgets = settings.budgets();
        assert_eq!(budgets.probe, Duration::from_millis(250));
        assert_eq!(budgets.cpu, Duration::from_secs(2));
    }

    #[test]
    fn values_above_the_ceilings_and_unknown_keys_are_refused() {
        let mut settings =
            InvestigationSettings { core_share: 0.5, ..InvestigationSettings::default() };
        assert_eq!(settings.validate(), Err(SettingsProblem::OutOfRange("core_share")));
        settings = InvestigationSettings {
            probe_budget: Duration::from_secs(1),
            ..InvestigationSettings::default()
        };
        assert_eq!(settings.validate(), Err(SettingsProblem::OutOfRange("probe_budget")));
        settings = InvestigationSettings {
            log_files: vec!["rel".into()],
            ..InvestigationSettings::default()
        };
        assert_eq!(settings.validate(), Err(SettingsProblem::LogFiles));
        assert!(toml_like("enabld = true").is_err());
    }

    fn toml_like(text: &str) -> Result<InvestigationSettings, serde_json::Error> {
        let (key, value) = text.split_once(" = ").unwrap();
        serde_json::from_str(&format!("{{\"{key}\":{value}}}"))
    }

    #[test]
    fn the_thread_clock_moves_forward_while_work_is_done() {
        let clock = ThreadCpu;
        let before = clock.now();
        let mut sum = 0_u64;
        for n in 0..2_000_000_u64 {
            sum = sum.wrapping_add(n * n);
        }
        assert!(sum > 0);
        assert!(clock.now() > before);
    }
}
