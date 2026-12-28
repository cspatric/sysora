use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DecodeError {
    #[error("input ends while reading {what}")]
    Truncated { what: &'static str },
    #[error("a varint is longer than ten bytes or does not fit in 64 bits")]
    BadVarint,
    #[error("field number {0} is outside the valid range")]
    BadFieldNumber(u64),
    #[error("wire type {0} is not supported")]
    UnsupportedWireType(u8),
    #[error("field {field} must use the {expected} wire type")]
    WireTypeMismatch { field: &'static str, expected: &'static str },
    #[error("field {field} is not valid UTF-8")]
    InvalidUtf8 { field: &'static str },
    #[error("field {field} is {len} bytes, above the limit of {max} bytes")]
    FieldTooLong { field: &'static str, len: usize, max: usize },
    #[error("field {field} repeats more than {max} times")]
    TooMany { field: &'static str, max: usize },
    #[error("field {field} holds a value outside its range")]
    OutOfRange { field: &'static str },
    #[error("decoding would use more than the budget of {budget} bytes")]
    BudgetExceeded { budget: usize },
    #[error("frame type {0} is not known")]
    UnknownFrameType(u8),
    #[error("frame flags {0:#04x} are reserved and must be zero")]
    ReservedFlags(u8),
    #[error("a {frame_type} frame of {len} bytes is above the limit of {max} bytes")]
    FrameTooLarge { frame_type: &'static str, len: u32, max: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum EncodeError {
    #[error("field {field} is {len} bytes, above the limit of {max} bytes")]
    FieldTooLong { field: &'static str, len: usize, max: usize },
    #[error("field {field} has {count} entries, above the limit of {max}")]
    TooMany { field: &'static str, count: usize, max: usize },
    #[error("a {frame_type} payload of {len} bytes is above the limit of {max} bytes")]
    PayloadTooLarge { frame_type: &'static str, len: usize, max: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NegotiationError {
    #[error("version range {min}..={max} is empty or starts below 1")]
    InvalidRange { min: u32, max: u32 },
    #[error(
        "no common protocol version: local {local_min}..={local_max}, remote {remote_min}..={remote_max}"
    )]
    NoCommonVersion { local_min: u32, local_max: u32, remote_min: u32, remote_max: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LimitsError {
    #[error("limit {field} must not be zero")]
    Zero { field: &'static str },
    #[error("limit {field} is {value}, above the ceiling of {ceiling}")]
    AboveCeiling { field: &'static str, value: u32, ceiling: u32 },
    #[error("a frame of {max_frame_bytes} bytes cannot carry a record of {record_bytes} bytes")]
    FrameTooSmall { max_frame_bytes: u32, record_bytes: u32 },
}
