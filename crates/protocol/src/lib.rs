#![doc = include_str!("../README.md")]

mod error;
mod frame;
mod limits;
mod message;
mod version;
mod wire;

pub use error::{DecodeError, EncodeError, LimitsError, NegotiationError};
pub use frame::{FRAME_HEADER_LEN, FrameHeader, FrameType};
pub use limits::{
    ACK_FRAME_BYTES, DECODE_SLACK_BYTES, GOODBYE_FRAME_BYTES, HANDSHAKE_FRAME_BYTES,
    HARD_MAX_BATCH_RECORDS, HARD_MAX_FRAME_BYTES, HEARTBEAT_FRAME_BYTES, Limits,
    RECORD_OVERHEAD_BYTES,
};
pub use message::{
    Ack, Batch, EnrollRequest, EnrollResponse, ErrorCode, ErrorFrame, Goodbye, Heartbeat, Hello,
    MAX_BOOT_ID_LEN, MAX_CAPABILITIES, MAX_CAPABILITY_LEN, MAX_CERTIFICATE_LEN,
    MAX_CONTENT_TYPE_LEN, MAX_ID_LEN, MAX_KEY_MATERIAL_LEN, MAX_MESSAGE_LEN, MAX_NAME_LEN,
    MAX_REASON_LEN, MAX_RESOURCE_ENTRIES, MAX_RESOURCE_KEY_LEN, MAX_RESOURCE_VALUE_LEN,
    MAX_TOKEN_LEN, MAX_VERSION_LEN, Message, Outcome, RECORD_FIXED_OVERHEAD, Record, RecordKind,
    Rejection, RenewRequest, RenewResponse, SpoolStats, Welcome,
};
pub use version::{
    ALPN_ENROLL, ALPN_SESSION, MIN_PROTOCOL_VERSION, PROTOCOL_VERSION, VersionRange, negotiate,
};
