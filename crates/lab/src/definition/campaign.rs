use serde::Deserialize;

use super::DefinitionError;
use super::catalog::BACKGROUNDS;
use crate::util::valid_identifier;

pub const MAXIMUM_RUNS: u32 = 9999;
pub const MAXIMUM_PHASE_SECONDS: u32 = 3600;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MixedFault {
    pub fault: String,
    pub offset_seconds: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mixed {
    pub id: String,
    pub background: Vec<String>,
    pub fault: Vec<MixedFault>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Campaign {
    pub schema: u32,
    pub id: String,
    pub description: String,
    pub environment: String,
    pub interval_seconds: u32,
    pub lead_seconds: u32,
    pub fault_seconds: u32,
    pub tail_seconds: u32,
    pub runs_per_fault: u32,
    pub fault_free_runs: u32,
    pub faults: Vec<String>,
    #[serde(default)]
    pub mixed: Vec<Mixed>,
}

impl Campaign {
    pub fn validate(&self) -> Result<(), DefinitionError> {
        let id = self.id.as_str();
        if !valid_identifier(id) {
            return Err(DefinitionError::invalid(id, "the id must be lower case kebab"));
        }
        if !(1..=60).contains(&self.interval_seconds) {
            return Err(DefinitionError::invalid(id, "interval_seconds must be from 1 to 60"));
        }
        for (name, value) in [
            ("lead_seconds", self.lead_seconds),
            ("fault_seconds", self.fault_seconds),
            ("tail_seconds", self.tail_seconds),
        ] {
            if !(1..=MAXIMUM_PHASE_SECONDS).contains(&value) {
                return Err(DefinitionError::invalid(
                    id,
                    &format!("{name} must be from 1 to 3600"),
                ));
            }
        }
        if self.runs_per_fault > MAXIMUM_RUNS || self.fault_free_runs > MAXIMUM_RUNS {
            return Err(DefinitionError::invalid(id, "a run count is above 9999"));
        }
        if self.faults.is_empty() && self.mixed.is_empty() && self.fault_free_runs == 0 {
            return Err(DefinitionError::invalid(id, "the campaign runs nothing"));
        }
        for mixed in &self.mixed {
            if !valid_identifier(&mixed.id) || mixed.fault.len() < 2 {
                return Err(DefinitionError::invalid(id, "a mixed run needs an id and two faults"));
            }
            if let Some(unknown) =
                mixed.background.iter().find(|b| !BACKGROUNDS.contains(&b.as_str()))
            {
                return Err(DefinitionError::invalid(id, &format!("unknown background {unknown}")));
            }
            if mixed.fault.iter().any(|entry| entry.offset_seconds > self.fault_seconds) {
                return Err(DefinitionError::invalid(
                    id,
                    "a mixed offset is after the fault phase",
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Campaign, Mixed, MixedFault};

    fn campaign() -> Campaign {
        Campaign {
            schema: 1,
            id: "short".to_owned(),
            description: "d".to_owned(),
            environment: "laptop-one-host".to_owned(),
            interval_seconds: 1,
            lead_seconds: 75,
            fault_seconds: 40,
            tail_seconds: 35,
            runs_per_fault: 5,
            fault_free_runs: 5,
            faults: vec!["cpu-runaway".to_owned()],
            mixed: Vec::new(),
        }
    }

    #[test]
    fn a_sound_campaign_validates() {
        campaign().validate().unwrap();
    }

    #[test]
    fn intervals_phases_and_counts_are_bounded() {
        let mut bad = campaign();
        bad.interval_seconds = 61;
        assert!(bad.validate().is_err());
        let mut bad = campaign();
        bad.fault_seconds = 0;
        assert!(bad.validate().is_err());
        let mut bad = campaign();
        bad.runs_per_fault = 10_000;
        assert!(bad.validate().is_err());
        let mut bad = campaign();
        bad.faults.clear();
        bad.fault_free_runs = 0;
        assert!(bad.validate().is_err());
    }

    #[test]
    fn a_mixed_run_needs_two_faults_inside_the_fault_phase() {
        let fault =
            |name: &str, offset| MixedFault { fault: name.to_owned(), offset_seconds: offset };
        let mut good = campaign();
        good.mixed.push(Mixed {
            id: "mixed-1".to_owned(),
            background: vec!["web-server".to_owned()],
            fault: vec![fault("cpu-runaway", 0), fault("disk-fill-linear", 20)],
        });
        good.validate().unwrap();
        good.mixed[0].fault[1].offset_seconds = 41;
        assert!(good.validate().is_err());
        good.mixed[0].fault[1].offset_seconds = 10;
        good.mixed[0].background = vec!["mainframe".to_owned()];
        assert!(good.validate().is_err());
        good.mixed[0].background.clear();
        good.mixed[0].fault.pop();
        assert!(good.validate().is_err());
    }
}
