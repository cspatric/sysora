use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const MIB: u64 = 1024 * 1024;
pub const MIN_WINDOW_ROUNDS: u32 = 3;

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BudgetConfig {
    pub governor: bool,
    pub cpu_percent: f64,
    pub memory_mb: u64,
    pub round_share: f64,
    pub queue_fill: f64,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub window: Duration,
    pub windows_to_degrade: u32,
    pub windows_to_recover: u32,
    pub degrade_above: f64,
    pub recover_below: f64,
    pub hard_cap: f64,
    pub windows_to_exit: u32,
}

impl Default for BudgetConfig {
    fn default() -> Self {
        Self {
            governor: true,
            cpu_percent: 1.0,
            memory_mb: 100,
            round_share: 0.5,
            queue_fill: 0.5,
            window: Duration::from_secs(60),
            windows_to_degrade: 3,
            windows_to_recover: 3,
            degrade_above: 0.8,
            recover_below: 0.6,
            hard_cap: 1.5,
            windows_to_exit: 3,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Error)]
pub enum BudgetProblem {
    #[error("budget.cpu_percent must be a number above zero, found {0}")]
    CpuBudget(f64),
    #[error("budget.memory_mb must be greater than zero")]
    MemoryBudget,
    #[error("budget.round_share must be above 0 and at most 1, found {0}")]
    RoundShare(f64),
    #[error("budget.queue_fill must be above 0 and below 1, found {0}")]
    QueueFill(f64),
    #[error("budget.window must be greater than zero")]
    NoWindow,
    #[error("budget.windows_to_degrade, windows_to_recover and windows_to_exit must be at least 1")]
    NoWindows,
    #[error(
        "budget needs 0 < recover_below < degrade_above < 1 < hard_cap, found {recover}, {degrade} and {hard}"
    )]
    Thresholds { recover: f64, degrade: f64, hard: f64 },
}

impl BudgetConfig {
    pub fn validate(&self) -> Result<(), BudgetProblem> {
        if !(self.cpu_percent.is_finite() && self.cpu_percent > 0.0) {
            return Err(BudgetProblem::CpuBudget(self.cpu_percent));
        }
        if self.memory_mb == 0 {
            return Err(BudgetProblem::MemoryBudget);
        }
        if !(self.round_share.is_finite() && self.round_share > 0.0 && self.round_share <= 1.0) {
            return Err(BudgetProblem::RoundShare(self.round_share));
        }
        if !(self.queue_fill.is_finite() && self.queue_fill > 0.0 && self.queue_fill < 1.0) {
            return Err(BudgetProblem::QueueFill(self.queue_fill));
        }
        if self.window.is_zero() {
            return Err(BudgetProblem::NoWindow);
        }
        if self.windows_to_degrade == 0 || self.windows_to_recover == 0 || self.windows_to_exit == 0
        {
            return Err(BudgetProblem::NoWindows);
        }
        let (recover, degrade, hard) = (self.recover_below, self.degrade_above, self.hard_cap);
        let ordered = recover.is_finite()
            && degrade.is_finite()
            && hard.is_finite()
            && 0.0 < recover
            && recover < degrade
            && degrade < 1.0
            && 1.0 < hard;
        if !ordered {
            return Err(BudgetProblem::Thresholds { recover, degrade, hard });
        }
        Ok(())
    }

    pub fn rounds_per_window(&self, interval: Duration) -> u32 {
        let rounds = self.window.as_nanos().div_ceil(interval.as_nanos().max(1));
        u32::try_from(rounds).unwrap_or(u32::MAX).max(MIN_WINDOW_ROUNDS)
    }

    pub fn memory_bytes(&self, model_bytes: u64) -> u64 {
        self.memory_mb.saturating_mul(MIB).saturating_add(model_bytes)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{BudgetConfig, BudgetProblem, MIB};

    #[test]
    fn the_defaults_are_the_envelope_of_the_budgets_page_and_are_valid() {
        let config = BudgetConfig::default();
        assert!(config.governor);
        assert_eq!(config.cpu_percent, 1.0);
        assert_eq!(config.memory_mb, 100);
        assert_eq!((config.windows_to_degrade, config.windows_to_recover), (3, 3));
        assert_eq!(config.degrade_above, 0.8);
        assert!(config.validate().is_ok());
    }

    #[test]
    fn a_window_is_at_least_three_rounds_whatever_the_interval() {
        let config = BudgetConfig::default();
        assert_eq!(config.rounds_per_window(Duration::from_secs(10)), 6);
        assert_eq!(config.rounds_per_window(Duration::from_secs(1)), 60);
        assert_eq!(config.rounds_per_window(Duration::from_secs(60)), 3);
        assert_eq!(config.rounds_per_window(Duration::from_secs(3_600)), 3);
        assert_eq!(config.rounds_per_window(Duration::from_secs(25)), 3);
    }

    #[test]
    fn the_memory_budget_adds_the_models_that_are_loaded() {
        let config = BudgetConfig::default();
        assert_eq!(config.memory_bytes(0), 100 * MIB);
        assert_eq!(config.memory_bytes(7 * MIB), 107 * MIB);
        assert_eq!(config.memory_bytes(u64::MAX), u64::MAX);
    }

    #[test]
    fn nonsense_is_refused_with_the_name_of_the_key() {
        let bad = |change: fn(&mut BudgetConfig)| {
            let mut config = BudgetConfig::default();
            change(&mut config);
            config.validate().unwrap_err()
        };
        assert!(matches!(bad(|config| config.cpu_percent = 0.0), BudgetProblem::CpuBudget(_)));
        assert!(matches!(bad(|config| config.cpu_percent = f64::NAN), BudgetProblem::CpuBudget(_)));
        assert_eq!(bad(|config| config.memory_mb = 0), BudgetProblem::MemoryBudget);
        assert!(matches!(bad(|config| config.round_share = 1.5), BudgetProblem::RoundShare(_)));
        assert!(matches!(bad(|config| config.queue_fill = 1.0), BudgetProblem::QueueFill(_)));
        assert_eq!(bad(|config| config.window = Duration::ZERO), BudgetProblem::NoWindow);
        assert_eq!(bad(|config| config.windows_to_degrade = 0), BudgetProblem::NoWindows);
        assert_eq!(bad(|config| config.windows_to_exit = 0), BudgetProblem::NoWindows);
        for change in [
            (|config: &mut BudgetConfig| config.degrade_above = 1.2) as fn(&mut BudgetConfig),
            |config| config.recover_below = 0.9,
            |config| config.hard_cap = 1.0,
            |config| config.recover_below = 0.0,
        ] {
            assert!(matches!(bad(change), BudgetProblem::Thresholds { .. }));
        }
        assert!(bad(|config| config.memory_mb = 0).to_string().contains("budget.memory_mb"));
    }

    #[test]
    fn unknown_keys_are_rejected_and_the_round_trip_is_exact() {
        assert!(toml::from_str::<BudgetConfig>("cpu = 1").is_err());
        let config = BudgetConfig {
            cpu_percent: 0.5,
            window: Duration::from_secs(90),
            ..BudgetConfig::default()
        };
        let text = toml::to_string(&config).unwrap();
        assert_eq!(toml::from_str::<BudgetConfig>(&text).unwrap(), config);
    }
}
