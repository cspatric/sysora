use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pause {
    pub by: String,
    pub reason: String,
}

impl Pause {
    pub fn new(by: impl Into<String>, reason: impl Into<String>) -> Self {
        Self { by: by.into(), reason: reason.into() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourcePlan {
    every: u32,
    pause: Option<Pause>,
}

impl SourcePlan {
    pub const EVERY_ROUND: Self = Self { every: 1, pause: None };

    pub fn every(rounds: u32) -> Self {
        Self { every: rounds.max(1), pause: None }
    }

    pub fn paused(pause: Pause) -> Self {
        Self { every: 1, pause: Some(pause) }
    }

    pub fn rounds(&self) -> u32 {
        self.every
    }

    pub fn pause(&self) -> Option<&Pause> {
        self.pause.as_ref()
    }

    pub fn is_paused(&self) -> bool {
        self.pause.is_some()
    }

    pub fn is_due(&self, round: u64) -> bool {
        let offset = round % u64::from(self.every);
        offset == 0
    }
}

impl Default for SourcePlan {
    fn default() -> Self {
        Self::EVERY_ROUND
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PausedSource {
    pub collector: &'static str,
    pub pause: Pause,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceRun {
    pub collector: &'static str,
    pub samples: usize,
    pub duration: Duration,
    pub failed: bool,
}

#[cfg(test)]
mod tests {
    use super::{Pause, SourcePlan};

    #[test]
    fn the_default_plan_runs_in_every_round() {
        let plan = SourcePlan::default();
        assert_eq!(plan.rounds(), 1);
        assert!(!plan.is_paused());
        assert!((0..100).all(|round| plan.is_due(round)));
    }

    #[test]
    fn a_plan_runs_in_the_rounds_that_are_multiples_of_its_period() {
        let plan = SourcePlan::every(3);
        let due: Vec<u64> = (0..10).filter(|round| plan.is_due(*round)).collect();
        assert_eq!(due, [0, 3, 6, 9]);
    }

    #[test]
    fn a_period_of_zero_is_read_as_every_round() {
        assert_eq!(SourcePlan::every(0).rounds(), 1);
    }

    #[test]
    fn a_paused_plan_names_who_paused_it_and_why() {
        let plan = SourcePlan::paused(Pause::new("governor", "level minimal"));
        assert!(plan.is_paused());
        assert_eq!(plan.pause().map(|pause| pause.by.as_str()), Some("governor"));
        assert_eq!(plan.pause().map(|pause| pause.reason.as_str()), Some("level minimal"));
    }
}
