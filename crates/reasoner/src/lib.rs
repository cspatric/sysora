#![doc = include_str!("../README.md")]

mod bridge;
mod casetool;
mod context;
mod diagnosis;
mod driver;
mod error;
pub mod eval;
mod evidence;
mod probes;
mod report;
mod revise;
mod role;
mod snapshot;
#[cfg(test)]
mod testing;
mod trajectory;
mod verify;

pub use bridge::{
    Discovery, Fault, FaultKind, GatewayModel, Mode, ModelStats, SharedStats, TargetFacts,
    discover, new_stats,
};
pub use casetool::{CaseRead, SECTIONS};
pub use context::{Context, DATA_CLOSE, DATA_OPEN, Omitted, build as build_context, redactor};
pub use diagnosis::{
    Confidence, DIAGNOSIS_SCHEMA, Diagnosis, Falsifier, FalsifierOutcome, FalsifierResult,
    Hypothesis, MAX_ANSWER_BYTES, Proposal, ProposedHypothesis, Quote,
};
pub use driver::{
    DryRun, Environment, ModelHandle, Reasoner, ToolInfo, default_engine, dry_run, session_id,
};
pub use error::ReasonerError;
pub use evidence::{EvidenceTable, Item};
pub use probes::{
    CHECK_EVIDENCE, Ledger, LocalProbes, MODEL_EVIDENCE, Origin, ProbeArgs, ProbeTool, RunRecord,
};
pub use report::{
    CheckView, ContextSummary, EXIT_CANCELLED, EXIT_ERROR, EXIT_ESCALATED, EXIT_VERIFIED,
    Escalation, ModelSummary, ProbeSummary, REPORT_SCHEMA, Reason, Report, Spend, Status, Tried,
    VerificationSummary,
};
pub use revise::{Stance, contradiction_factor, stance};
pub use role::{
    CAPABILITY_CASE, CAPABILITY_PROBE, CHECKER_ROLE, ContextBudget, MODEL_PROBES, ProbeAllowance,
    ROLE_NAME, Role, SessionLimits, TOOL_CASE_READ, TOOL_PROBE_RUN,
};
pub use snapshot::{CgroupSnapshot, HostSnapshot, Materialized, basis_points, pressure_text};
pub use sysora_cognition::{CaseFile, MAX_CASE_BYTES};
pub use trajectory::{
    Export, Source, TRAJECTORY_SCHEMA, Terms, append as append_trajectory, line as trajectory_line,
};
pub use verify::{DiagnosisVerifier, Evaluation, Findings, SharedFindings};
