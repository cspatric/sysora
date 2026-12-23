use std::fmt;
use std::time::Duration;

use serde_json::{Value, json};
use sysora_audit::Digest;
use thiserror::Error;

use crate::cancel::CancelToken;
use crate::canonical::canonical_json;
use crate::clock::Clock;
use crate::grant::{Capability, Scope};
use crate::risk::{Cost, RiskClass, Sensitivity};
use crate::schema::{DefinitionError, Schema};

pub const MAX_OUTPUT_BYTES: usize = 256 * 1024;
pub const MIN_OUTPUT_BYTES: usize = 64;
pub const MAX_EVIDENCE_REFS: usize = 64;
pub const MAX_TOOL_TIMEOUT: Duration = Duration::from_secs(600);
pub const MAX_TOOL_NAME_BYTES: usize = 64;
pub const MAX_DESCRIPTION_BYTES: usize = 512;
pub const MAX_CAPABILITY_KINDS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Builtin,
    External,
}

impl Origin {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Builtin => "builtin",
            Self::External => "external",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Descriptor {
    pub name: String,
    pub description: String,
    pub risk: RiskClass,
    pub cost: Cost,
    pub input: Schema,
    pub output: Schema,
    pub output_sensitivity: Sensitivity,
    pub idempotent: bool,
    pub reversible: bool,
    pub capability_kinds: Vec<String>,
    pub max_output_bytes: usize,
    pub timeout: Duration,
    pub origin: Origin,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum DescriptorError {
    #[error("`{0}` is not a valid tool name, use lower case words joined by dots and underscores")]
    Name(String),
    #[error("the description must hold 1 to {MAX_DESCRIPTION_BYTES} bytes")]
    Description,
    #[error("the input of a tool is an object")]
    InputNotObject,
    #[error("the output of a tool is an object")]
    OutputNotObject,
    #[error("the input schema is invalid: {0}")]
    Input(DefinitionError),
    #[error("the output schema is invalid: {0}")]
    Output(DefinitionError),
    #[error("a tool names at most {MAX_CAPABILITY_KINDS} distinct, valid capability kinds")]
    CapabilityKinds,
    #[error("the output limit must be between {MIN_OUTPUT_BYTES} and {MAX_OUTPUT_BYTES} bytes")]
    OutputLimit,
    #[error("the timeout must be positive and at most {} seconds", MAX_TOOL_TIMEOUT.as_secs())]
    Timeout,
}

pub fn valid_tool_name(name: &str) -> bool {
    if name.is_empty() || name.len() > MAX_TOOL_NAME_BYTES {
        return false;
    }
    name.split('.').all(|word| {
        let mut bytes = word.bytes();
        bytes.next().is_some_and(|first| first.is_ascii_lowercase())
            && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    })
}

impl Descriptor {
    pub fn check(&self) -> Result<(), DescriptorError> {
        if !valid_tool_name(&self.name) {
            return Err(DescriptorError::Name(self.name.chars().take(40).collect()));
        }
        if self.description.is_empty() || self.description.len() > MAX_DESCRIPTION_BYTES {
            return Err(DescriptorError::Description);
        }
        if !matches!(self.input, Schema::Object(_)) {
            return Err(DescriptorError::InputNotObject);
        }
        if !matches!(self.output, Schema::Object(_)) {
            return Err(DescriptorError::OutputNotObject);
        }
        self.input.check_definition().map_err(DescriptorError::Input)?;
        self.output.check_definition().map_err(DescriptorError::Output)?;
        let mut kinds = self.capability_kinds.clone();
        kinds.sort();
        kinds.dedup();
        let sound = kinds.len() == self.capability_kinds.len()
            && kinds.len() <= MAX_CAPABILITY_KINDS
            && kinds.iter().all(|kind| Capability::any(kind).check().is_ok());
        if !sound {
            return Err(DescriptorError::CapabilityKinds);
        }
        if !(MIN_OUTPUT_BYTES..=MAX_OUTPUT_BYTES).contains(&self.max_output_bytes) {
            return Err(DescriptorError::OutputLimit);
        }
        if self.timeout.is_zero() || self.timeout > MAX_TOOL_TIMEOUT {
            return Err(DescriptorError::Timeout);
        }
        Ok(())
    }

    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "description": self.description,
            "risk": self.risk.name(),
            "cost": self.cost.units(),
            "input": self.input.to_json_schema(),
            "output": self.output.to_json_schema(),
            "output_sensitivity": self.output_sensitivity.name(),
            "idempotent": self.idempotent,
            "reversible": self.reversible,
            "capability_kinds": self.capability_kinds,
            "max_output_bytes": self.max_output_bytes,
            "timeout_ms": u64::try_from(self.timeout.as_millis()).unwrap_or(u64::MAX),
            "origin": self.origin.name(),
        })
    }

    pub fn digest(&self) -> Digest {
        Digest::of(canonical_json(&self.to_json()).as_bytes())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvidenceRef {
    pub kind: String,
    pub id: String,
}

impl EvidenceRef {
    pub fn new(kind: &str, id: &str) -> Self {
        Self { kind: kind.to_owned(), id: id.to_owned() }
    }
}

impl fmt::Display for EvidenceRef {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}:{}", self.kind, self.id)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolOutput {
    pub value: Value,
    pub evidence: Vec<EvidenceRef>,
}

impl ToolOutput {
    pub fn new(value: Value) -> Self {
        Self { value, evidence: Vec::new() }
    }

    #[must_use]
    pub fn citing(mut self, evidence: EvidenceRef) -> Self {
        self.evidence.push(evidence);
        self
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ToolError {
    #[error("the request cannot be served: {0}")]
    Invalid(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("the data is not available: {0}")]
    Unavailable(String),
    #[error("denied: {0}")]
    Denied(String),
    #[error("the tool ran out of time")]
    Timeout,
    #[error("the call was cancelled")]
    Cancelled,
    #[error("the tool failed: {0}")]
    Failed(String),
    #[error("the output was rejected: {0}")]
    OutputRejected(String),
}

#[derive(Clone, Debug)]
pub struct Handle {
    call: String,
    capabilities: Vec<Capability>,
    cancel: CancelToken,
}

impl Handle {
    pub fn granting(call: &str, capabilities: Vec<Capability>, cancel: CancelToken) -> Self {
        Self { call: call.to_owned(), capabilities, cancel }
    }

    pub fn call_id(&self) -> &str {
        &self.call
    }

    pub fn capabilities(&self) -> &[Capability] {
        &self.capabilities
    }

    pub fn permits(&self, kind: &str, name: &str) -> bool {
        let wanted = Capability::new(kind, Scope::Names { names: vec![name.to_owned()] });
        self.capabilities.iter().any(|held| held.covers(&wanted))
    }

    pub fn permits_path(&self, kind: &str, path: &str) -> bool {
        let wanted = Capability::new(kind, Scope::PathPrefix { prefix: path.to_owned() });
        self.capabilities.iter().any(|held| held.covers(&wanted))
    }

    pub fn holds(&self, kind: &str) -> bool {
        self.capabilities.iter().any(|held| held.kind == kind)
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    pub fn cancel_token(&self) -> &CancelToken {
        &self.cancel
    }
}

pub struct Execution<'a> {
    pub call: &'a str,
    pub arguments: &'a Value,
    pub handle: &'a Handle,
    pub clock: &'a dyn Clock,
}

impl fmt::Debug for Execution<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Execution").field("call", &self.call).finish_non_exhaustive()
    }
}

pub trait Tool: Send + Sync {
    fn descriptor(&self) -> &Descriptor;

    fn requirements(&self, arguments: &Value) -> Result<Vec<Capability>, ToolError>;

    fn execute(&self, execution: &Execution<'_>) -> Result<ToolOutput, ToolError>;
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::{
        Descriptor, DescriptorError, EvidenceRef, Handle, Origin, ToolOutput, valid_tool_name,
    };
    use crate::cancel::CancelToken;
    use crate::grant::{Capability, Scope};
    use crate::risk::{Cost, RiskClass, Sensitivity};
    use crate::schema::{ObjectSchema, Schema};

    pub fn descriptor(name: &str) -> Descriptor {
        Descriptor {
            name: name.to_owned(),
            description: "Reads a thing.".to_owned(),
            risk: RiskClass::Read,
            cost: Cost::new(1),
            input: Schema::object(ObjectSchema::new().required(
                "id",
                Schema::identifier(),
                "the id",
            )),
            output: Schema::object(ObjectSchema::new().required(
                "value",
                Schema::number(None, None),
                "the value",
            )),
            output_sensitivity: Sensitivity::Aggregate,
            idempotent: true,
            reversible: false,
            capability_kinds: vec!["thing.read".to_owned()],
            max_output_bytes: 4096,
            timeout: Duration::from_secs(5),
            origin: Origin::Builtin,
        }
    }

    #[test]
    fn tool_names_are_dotted_lower_case_words() {
        for good in ["a", "evidence.series", "incidents.list", "case.read_file", "x1.y2"] {
            assert!(valid_tool_name(good), "{good}");
        }
        for bad in ["", "A", "a..b", ".a", "a.", "a-b", "1a", "a b", &"a".repeat(65)] {
            assert!(!valid_tool_name(bad), "{bad}");
        }
    }

    #[test]
    fn a_sound_descriptor_passes_and_each_defect_is_named() {
        descriptor("thing.read").check().unwrap();
        let mut bad = descriptor("Bad Name");
        assert!(matches!(bad.check(), Err(DescriptorError::Name(_))));
        bad = descriptor("a");
        bad.description = String::new();
        assert_eq!(bad.check(), Err(DescriptorError::Description));
        bad = descriptor("a");
        bad.input = Schema::boolean();
        assert_eq!(bad.check(), Err(DescriptorError::InputNotObject));
        bad = descriptor("a");
        bad.output = Schema::boolean();
        assert_eq!(bad.check(), Err(DescriptorError::OutputNotObject));
        bad = descriptor("a");
        bad.capability_kinds = vec!["x".to_owned(), "x".to_owned()];
        assert_eq!(bad.check(), Err(DescriptorError::CapabilityKinds));
        bad = descriptor("a");
        bad.capability_kinds = vec!["Bad".to_owned()];
        assert_eq!(bad.check(), Err(DescriptorError::CapabilityKinds));
        bad = descriptor("a");
        bad.max_output_bytes = 1;
        assert_eq!(bad.check(), Err(DescriptorError::OutputLimit));
        bad = descriptor("a");
        bad.timeout = Duration::ZERO;
        assert_eq!(bad.check(), Err(DescriptorError::Timeout));
        bad = descriptor("a");
        bad.timeout = Duration::from_secs(601);
        assert_eq!(bad.check(), Err(DescriptorError::Timeout));
        bad = descriptor("a");
        bad.input = Schema::object(ObjectSchema::new().required("Bad", Schema::boolean(), ""));
        assert!(matches!(bad.check(), Err(DescriptorError::Input(_))));
    }

    #[test]
    fn the_digest_changes_with_anything_the_model_or_the_policy_relies_on() {
        let base = descriptor("thing.read");
        let digest = base.digest();
        assert_eq!(digest, descriptor("thing.read").digest());
        let mut changed = descriptor("thing.read");
        changed.description = "Reads a different thing.".to_owned();
        assert_ne!(digest, changed.digest());
        let mut changed = descriptor("thing.read");
        changed.risk = RiskClass::Privileged;
        assert_ne!(digest, changed.digest());
        let mut changed = descriptor("thing.read");
        changed.input =
            Schema::object(ObjectSchema::new().required("id", Schema::text(10), "the id"));
        assert_ne!(digest, changed.digest());
        let mut changed = descriptor("thing.read");
        changed.origin = Origin::External;
        assert_ne!(digest, changed.digest());
        let mut changed = descriptor("thing.read");
        changed.output_sensitivity = Sensitivity::Secret;
        assert_ne!(digest, changed.digest());
    }

    #[test]
    fn the_description_in_json_carries_the_schemas() {
        let value = descriptor("thing.read").to_json();
        assert_eq!(value["risk"], "read");
        assert_eq!(value["input"]["required"], json!(["id"]));
        assert_eq!(value["output"]["properties"]["value"]["type"], "number");
        assert_eq!(value["timeout_ms"], 5000);
    }

    #[test]
    fn a_handle_permits_only_what_it_was_given() {
        let handle = Handle::granting(
            "c1",
            vec![
                Capability::new("series.read", Scope::names(&["a"])),
                Capability::new("files.read", Scope::path_prefix("/var/lib")),
            ],
            CancelToken::new(),
        );
        assert!(handle.permits("series.read", "a"));
        assert!(!handle.permits("series.read", "b"));
        assert!(!handle.permits("other", "a"));
        assert!(handle.permits_path("files.read", "/var/lib/x"));
        assert!(!handle.permits_path("files.read", "/etc/x"));
        assert!(handle.holds("series.read"));
        assert!(!handle.holds("status.read"));
        assert_eq!(handle.call_id(), "c1");
    }

    #[test]
    fn a_handle_sees_cancellation() {
        let token = CancelToken::new();
        let handle = Handle::granting("c", Vec::new(), token.clone());
        assert!(!handle.is_cancelled());
        token.cancel();
        assert!(handle.is_cancelled());
    }

    #[test]
    fn evidence_references_print_as_kind_and_id() {
        let output =
            ToolOutput::new(json!({})).citing(EvidenceRef::new("series", "mem.used_percent"));
        assert_eq!(output.evidence[0].to_string(), "series:mem.used_percent");
    }
}
