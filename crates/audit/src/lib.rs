#![doc = include_str!("../README.md")]

mod digest;
mod entry;
mod error;
mod event;
mod key;
mod layout;
mod lines;
mod reader;
mod redact;
mod scan;
mod state;
mod tail;
mod verify;
mod writer;

pub use digest::{DIGEST_BYTES, Digest, DigestError, Tag};
pub use entry::{EntryView, MAX_ENTRY_BYTES, SCHEMA};
pub use error::AuditError;
pub use event::{
    ACTOR_ID_BYTES, Actor, ActorKind, ApprovalOutcome, BudgetRecord, CheckRecord, Decision, Event,
    PolicyOutcome, RollbackOutcome, ToolOutcome,
};
pub use key::{KEY_BYTES, Key, KeyError, KeyRef};
pub use reader::{DEFAULT_SHOWN, Filter, MAX_SHOWN, Shown, read_entries};
pub use redact::{EXCERPT_BYTES, Excerpt, clean_text};
pub use state::Head;
pub use verify::{
    Break, BreakKind, DEFAULT_MAX_ADVANCE, HeadPoint, Outcome, Report, VerifyOptions, Warning,
    verify,
};
pub use writer::{
    AuditConfig, DEFAULT_RETAIN_SEGMENTS, DEFAULT_SEGMENT_BYTES, MAX_REPLAY_ENTRIES,
    MAX_SEGMENT_BYTES, MIN_RETAIN_SEGMENTS, MIN_SEGMENT_BYTES, Receipt, Recovery, SyncMode, Writer,
};
