#![doc = include_str!("../README.md")]

mod charset;
mod detect;
mod egress;
mod engine;
mod kind;
mod report;
mod settings;
mod shape;
mod spans;
mod stream;

pub use egress::{Destination, DestinationError, EgressPolicy, Pattern, Reason, Rule, Verdict};
pub use engine::{GROWTH_FACTOR, GROWTH_SLACK, MAX_INPUT_BYTES, Redact, Redacted, Redactor};
pub use kind::{Kind, LONGEST_MASK, MASK_PREFIX};
pub use report::Report;
pub use settings::{
    MAX_DESTINATIONS, MAX_ENTROPY_LENGTH, MAX_ENTROPY_THRESHOLD, MAX_EXTRA_KEYS, MAX_KEY_LENGTH,
    MIN_ENTROPY_LENGTH, MIN_ENTROPY_THRESHOLD, PrivacyProblem, PrivacySettings,
};
pub use stream::LineRedactor;
