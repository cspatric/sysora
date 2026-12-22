#![doc = include_str!("../README.md")]

mod candidates;
mod copy;
mod error;
mod fingerprint;
mod gitwrite;
mod incident;
mod locate;
mod source;
mod util;
mod workspace;

pub use candidates::{Extracted, PathMention, extract};
pub use copy::{CopyLimits, CopyReport, copy_tree, link_stays_inside};
pub use error::CoderError;
pub use fingerprint::{TreeDigest, digest_tree};
pub use gitwrite::{GitStore, Identity};
pub use incident::{Incident, IncidentOrigin, MAX_INCIDENT_BYTES};
pub use locate::{
    Candidate, CommitNote, LocateOptions, LocateStatus, Location, Signal, SignalKind, Strength,
    locate,
};
pub use source::{Source, SourceKind, SourceSummary};
pub use workspace::{RunTree, Workspace};
