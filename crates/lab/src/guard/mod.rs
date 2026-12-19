mod marker;
mod observe;
mod rules;

use std::path::{Path, PathBuf};

use sysora_host::HostPaths;
use thiserror::Error;

pub use marker::{DEFAULT_MARKER, Marker, host_identity};
pub use observe::{HostState, observe};
pub use rules::{Observation, Rule, Thresholds, evaluate};

#[derive(Debug, Error)]
pub enum GuardError {
    #[error("fault injection needs the --disposable flag: this host must be disposable")]
    NotFlagged,
    #[error(
        "{} does not exist: create the marker with `sysora-lab mark` on a host that is disposable",
        .0.display()
    )]
    NoMarker(PathBuf),
    #[error("{} is not a valid marker: {detail}", path.display())]
    BadMarker { path: PathBuf, detail: String },
    #[error("{} was made for another host", .0.display())]
    MarkerForAnotherHost(PathBuf),
    #[error("{} already exists, the marker is never overwritten", .0.display())]
    MarkerExists(PathBuf),
    #[error("cannot write {}: {source}", path.display())]
    MarkerWrite { path: PathBuf, source: std::io::Error },
    #[error("this host looks like a server with workloads: {}", join(.0))]
    Refused(Vec<String>),
    #[error("{0} cannot be accepted: it is not a refusal rule")]
    NotAcceptable(String),
    #[error("accepting {0} needs a reason")]
    AcceptanceWithoutReason(String),
}

fn join(items: &[String]) -> String {
    items.join("; ")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Acceptance {
    pub rule: Rule,
    pub reason: String,
}

impl Acceptance {
    pub fn parse(text: &str) -> Result<Self, GuardError> {
        let (name, reason) = text.split_once('=').unwrap_or((text, ""));
        let rule = Rule::parse(name.trim())
            .ok_or_else(|| GuardError::NotAcceptable(name.trim().to_owned()))?;
        if reason.trim().is_empty() {
            return Err(GuardError::AcceptanceWithoutReason(name.trim().to_owned()));
        }
        Ok(Self { rule, reason: reason.trim().to_owned() })
    }
}

#[derive(Clone, Debug)]
pub struct Guard {
    pub flagged: bool,
    pub marker: PathBuf,
    pub accepted: Vec<Acceptance>,
    pub thresholds: Thresholds,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GuardReport {
    pub observations: Vec<Observation>,
    pub accepted: Vec<Acceptance>,
    pub state: HostState,
}

impl Guard {
    pub fn new(flagged: bool, marker: impl Into<PathBuf>) -> Self {
        Self {
            flagged,
            marker: marker.into(),
            accepted: Vec::new(),
            thresholds: Thresholds::default(),
        }
    }

    pub fn check(&self, paths: &HostPaths) -> Result<GuardReport, GuardError> {
        if !self.flagged {
            return Err(GuardError::NotFlagged);
        }
        Marker::verify(&self.marker, paths)?;
        let state = observe(paths);
        let observations = evaluate(&state, &self.thresholds);
        let mut refused = Vec::new();
        let mut used = Vec::new();
        for observation in observations.iter().filter(|observation| observation.tripped) {
            match self.accepted.iter().find(|acceptance| acceptance.rule == observation.rule) {
                Some(acceptance) => used.push(acceptance.clone()),
                None => refused.push(format!(
                    "{} ({}; accept it with --accept {}=REASON only if you are sure)",
                    observation.rule.name(),
                    observation.detail,
                    observation.rule.name()
                )),
            }
        }
        if refused.is_empty() {
            Ok(GuardReport { observations, accepted: used, state })
        } else {
            Err(GuardError::Refused(refused))
        }
    }

    pub fn marker_path(&self) -> &Path {
        &self.marker
    }
}

#[cfg(test)]
mod tests;
