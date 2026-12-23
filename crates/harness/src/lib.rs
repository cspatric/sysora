#![doc = include_str!("../README.md")]

mod budget;
mod context;
mod error;
mod harness;
mod hooks;
mod model;
mod session;
mod taint;
mod verify;
mod wire;

pub use budget::{Budget, BudgetKind, Spent};
pub use context::{KEEP_RECENT_RESULTS, SYSTEM, build as build_request, reserved_specs};
pub use error::{HarnessError, SessionError};
pub use harness::{
    APPROVAL_LIFETIME, Decided, Harness, HarnessConfig, MAX_CALLS_PER_STEP, Outcome,
    PendingApproval, Resolution,
};
pub use hooks::{HookVerdict, Hooks, ToolEvent};
pub use model::{
    LanguageModel, Message, ModelCall, ModelError, ModelRequest, ModelResponse, Part, Role, Stop,
    ToolSpec, Usage,
};
pub use session::{
    Entry, Failpoint, Fault, Log, MAX_ENTRY_BYTES, MAX_LOG_BYTES, Opened, Pending, Replies,
    SessionStore, State, Terminal, ToolResult, valid_id,
};
pub use taint::{derived_arguments, tainted_leaves};
pub use verify::{
    Answer, Claim, Expect, PipelineV1, Probe, ProbeRunner, Verdict, Verification, Verifier,
    parse_answer,
};
pub use wire::{MAX_WIRE_NAME_BYTES, WireNames, is_wire_safe, wire_tool_name};
