#![doc = include_str!("../README.md")]

mod copy;
mod error;
mod fingerprint;
mod source;
mod util;
mod workspace;

pub use copy::{CopyLimits, CopyReport, copy_tree, link_stays_inside};
pub use error::CoderError;
pub use fingerprint::{TreeDigest, digest_tree};
pub use source::{Source, SourceKind, SourceSummary};
pub use workspace::{RunTree, Workspace};
