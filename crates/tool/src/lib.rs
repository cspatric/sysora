#![doc = include_str!("../README.md")]

mod approval;
mod call;
mod cancel;
mod canonical;
mod clock;
mod grant;
mod registry;
mod risk;
mod schema;
mod tool;

pub use approval::{
    Approval, ApprovalError, CLOCK_SKEW, DEFAULT_LEDGER_CAPACITY, MAX_APPROVAL_LIFETIME,
    NonceLedger,
};
pub use call::Call;
pub use cancel::CancelToken;
pub use canonical::{action_digest, canonical_json};
pub use clock::{Clock, ManualClock, SystemClock};
pub use grant::{
    Capability, Grant, GrantError, MAX_CAPABILITIES, MAX_GRANT_DEPTH, Narrowing, Scope,
    path_is_within,
};
pub use registry::{
    Admission, MAX_ARGUMENT_BYTES, MAX_SEARCH_RESULTS, MAX_TOOLS, Prepared, Refusal, Registry,
    RegistryError, ToolFacts, ToolSummary,
};
pub use risk::{Cost, ParseNameError, Provenance, RiskClass, Sensitivity};
pub use schema::{
    DefinitionError, MAX_DEPTH, MAX_IDENTIFIER_BYTES, MAX_PATH_BYTES, MAX_TEXT_BYTES, ObjectSchema,
    Problem, Property, Schema, SchemaError, TextFormat, check_identifier, check_path,
    valid_property_name,
};
pub use tool::{
    Descriptor, DescriptorError, EvidenceRef, Execution, Handle, MAX_EVIDENCE_REFS,
    MAX_OUTPUT_BYTES, Origin, Tool, ToolError, ToolOutput, valid_tool_name,
};
