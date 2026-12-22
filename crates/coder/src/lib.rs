#![doc = include_str!("../README.md")]

mod candidates;
mod compare;
mod copy;
mod error;
mod fingerprint;
mod gitwrite;
mod incident;
mod locate;
mod measure;
mod parse;
mod review;
mod role;
mod source;
#[cfg(test)]
mod testkit;
mod testplan;
mod testrun;
mod tools;
mod treediff;
mod util;
mod verify;
mod workspace;

pub use candidates::{Extracted, PathMention, extract};
pub use compare::{Change, Comparison, TestChange, compare};
pub use copy::{CopyLimits, CopyReport, copy_tree, link_stays_inside};
pub use error::CoderError;
pub use fingerprint::{TreeDigest, digest_tree};
pub use gitwrite::{GitStore, Identity};
pub use incident::{Incident, IncidentOrigin, MAX_INCIDENT_BYTES};
pub use locate::{
    Candidate, CommitNote, LocateOptions, LocateStatus, Location, Signal, SignalKind, Strength,
    locate,
};
pub use measure::{
    MAX_REPETITIONS, MeasureOptions, Measurement, Reliability, RunSummary, TestVerdict, Verdict,
    measure,
};
pub use parse::{MAX_TESTS, OutputFormat, Parsed, TestResult, TestStatus, parse};
pub use review::{
    Finding, Review, ReviewOptions, Rule, Severity, applies_cleanly, changes_mode,
    is_protected_path, review, review_diff,
};
pub use role::{Permissions, Role, SessionLimits};
pub use source::{Source, SourceKind, SourceSummary};
pub use testplan::{Runner, TestCommand, TestPlan, detect_runner, plan};
pub use testrun::{
    ExecutorInfo, RunSettings, RunStatus, SEED_VARIABLE, SUITE, SandboxExecutor, TestExecutor,
    TestRun, build_argv, build_env, classify,
};
pub use tools::{RunRecord, Shared, SharedParts, registry};
pub use treediff::{ChangeKind, ChangedFile, TreeDiff, diff_trees};
pub use verify::{
    Assessment, Check, CheckOutcome, DiffVerifier, Judge, JudgeParts, Judgement, Proof,
};
pub use workspace::{RunTree, Workspace};
