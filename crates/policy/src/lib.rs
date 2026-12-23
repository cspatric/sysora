#![doc = include_str!("../README.md")]

mod autonomy;
mod build;
mod calendar;
mod decide;
mod decision;
mod describe;
mod engine;
mod error;
mod matcher;
mod policy;
mod rate;
mod raw;
mod request;
mod resolve;
mod role;
mod rule;
mod simulate;
mod trust;
mod window;

pub use autonomy::Autonomy;
pub use calendar::{DateError, Weekday, format_utc, parse_utc};
pub use decide::{decide, evaluate};
pub use decision::{ApprovalReason, Decision, DenyReason, Evaluation, Step, StepResult, Verdict};
pub use describe::describe;
pub use engine::{Authorization, Engine, LoadReport, PolicyStore, load_policy};
pub use error::{
    MAX_ARGUMENTS, MAX_NAME_BYTES, MAX_NOTE_BYTES, MAX_POLICY_BYTES, MAX_ROLES, MAX_RULES,
    MAX_WINDOWS, PolicyError, Problem,
};
pub use matcher::{
    MAX_ELEMENTS, MAX_ENUM_BYTES, MAX_ENUM_VALUES, MAX_ROOTS, Match, Matcher, MatcherError,
    Verdicts,
};
pub use policy::{FORMAT_VERSION, Policy, Warning, WarningKind};
pub use rate::{
    MAX_RATE_CALLS, MAX_RATE_PERIOD, MIN_RATE_PERIOD, RateError, RateLedger, RateLimit,
    RateSnapshot,
};
pub use request::{MAX_PATH_ARGUMENTS, Request};
pub use resolve::{FixedResolver, FsResolver, PathResolver, ResolvedPath};
pub use role::Role;
pub use rule::{ApprovalMode, Effect, Miss, Roles, Rule, ToolPattern, Unlisted};
pub use simulate::{
    CallSpec, FactSource, MAX_CALL_FILE_BYTES, MAX_CALLS, Simulated, SimulationError, parse_calls,
    simulate,
};
pub use trust::{Trust, TrustError, read_trusted};
pub use window::{Window, WindowError};
