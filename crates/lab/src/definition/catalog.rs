use serde::Deserialize;

use super::DefinitionError;
use crate::util::valid_identifier;

pub const GENERATORS: [&str; 9] =
    ["cpu", "memory", "disk", "inodes", "io", "descriptors", "processes", "web", "sockets"];

pub const BACKGROUNDS: [&str; 1] = ["web-server"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Split {
    Train,
    Validation,
    Test,
}

impl Split {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Train => "train",
            Self::Validation => "validation",
            Self::Test => "test",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Availability {
    RunsHere,
    CannotRunHere,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkloadKind {
    Generator,
    Program,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workload {
    pub id: String,
    pub split: Split,
    pub kind: WorkloadKind,
    pub name: String,
    pub description: String,
    pub status: Availability,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkloadsFile {
    pub schema: u32,
    pub workload: Vec<Workload>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Environment {
    pub id: String,
    pub description: String,
    pub status: Availability,
    pub reason: Option<String>,
    pub reference: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentsFile {
    pub schema: u32,
    pub environment: Vec<Environment>,
}

fn needs_reason(
    id: &str,
    status: Availability,
    reason: Option<&String>,
) -> Result<(), DefinitionError> {
    match (status, reason) {
        (Availability::CannotRunHere, None) => {
            Err(DefinitionError::invalid(id, "an entry that cannot run here needs a reason"))
        }
        (Availability::CannotRunHere, Some(text)) if text.trim().is_empty() => {
            Err(DefinitionError::invalid(id, "the reason is empty"))
        }
        (Availability::RunsHere, Some(_)) => {
            Err(DefinitionError::invalid(id, "an entry that runs here has no reason"))
        }
        _ => Ok(()),
    }
}

impl Workload {
    pub fn validate(&self) -> Result<(), DefinitionError> {
        if !valid_identifier(&self.id) {
            return Err(DefinitionError::invalid(&self.id, "the id must be lower case kebab"));
        }
        if self.description.trim().is_empty() || self.name.trim().is_empty() {
            return Err(DefinitionError::invalid(&self.id, "the name or description is empty"));
        }
        if self.status == Availability::RunsHere {
            if self.kind != WorkloadKind::Generator {
                return Err(DefinitionError::invalid(&self.id, "only a generator runs here"));
            }
            if !GENERATORS.contains(&self.name.as_str()) {
                return Err(DefinitionError::invalid(&self.id, "the generator does not exist"));
            }
        }
        needs_reason(&self.id, self.status, self.reason.as_ref())
    }
}

impl Environment {
    pub fn validate(&self) -> Result<(), DefinitionError> {
        if !valid_identifier(&self.id) {
            return Err(DefinitionError::invalid(&self.id, "the id must be lower case kebab"));
        }
        if self.description.trim().is_empty() {
            return Err(DefinitionError::invalid(&self.id, "the description is empty"));
        }
        needs_reason(&self.id, self.status, self.reason.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::{Availability, Split, Workload, WorkloadKind};

    fn generator() -> Workload {
        Workload {
            id: "cpu-generator".to_owned(),
            split: Split::Train,
            kind: WorkloadKind::Generator,
            name: "cpu".to_owned(),
            description: "Busy loops".to_owned(),
            status: Availability::RunsHere,
            reason: None,
        }
    }

    #[test]
    fn a_generator_that_exists_validates() {
        generator().validate().unwrap();
    }

    #[test]
    fn a_generator_that_does_not_exist_is_refused() {
        let mut workload = generator();
        workload.name = "quantum".to_owned();
        assert!(workload.validate().is_err());
    }

    #[test]
    fn a_program_cannot_claim_to_run_here() {
        let mut workload = generator();
        workload.kind = WorkloadKind::Program;
        assert!(workload.validate().is_err());
    }

    #[test]
    fn what_cannot_run_must_say_why_and_only_then() {
        let mut workload = generator();
        workload.kind = WorkloadKind::Program;
        workload.status = Availability::CannotRunHere;
        assert!(workload.validate().is_err());
        workload.reason = Some(" ".to_owned());
        assert!(workload.validate().is_err());
        workload.reason = Some("no broker is installed".to_owned());
        workload.validate().unwrap();
        let mut runs = generator();
        runs.reason = Some("why".to_owned());
        assert!(runs.validate().is_err());
    }
}
