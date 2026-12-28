use std::collections::BTreeMap;
use std::fmt;
use std::mem::size_of;

use crate::error::{DecodeError, EncodeError};
use crate::frame::{FRAME_HEADER_LEN, FrameHeader, FrameType};
use crate::limits::Limits;
use crate::wire::{Budget, Reader, Writer};

pub const MAX_VERSION_LEN: usize = 64;
pub const MAX_BOOT_ID_LEN: usize = 128;
pub const MAX_ID_LEN: usize = 128;
pub const MAX_CONTENT_TYPE_LEN: usize = 64;
pub const MAX_RESOURCE_ENTRIES: usize = 32;
pub const MAX_RESOURCE_KEY_LEN: usize = 64;
pub const MAX_RESOURCE_VALUE_LEN: usize = 256;
pub const MAX_CAPABILITIES: usize = 32;
pub const MAX_CAPABILITY_LEN: usize = 64;
pub const MAX_MESSAGE_LEN: usize = 512;
pub const MAX_REASON_LEN: usize = 256;
pub const MAX_TOKEN_LEN: usize = 128;
pub const MAX_KEY_MATERIAL_LEN: usize = 256;
pub const MAX_CERTIFICATE_LEN: usize = 8192;
pub const MAX_NAME_LEN: usize = 64;
pub const RECORD_FIXED_OVERHEAD: usize = 96;

pub(crate) const RECORD_STRUCT_BYTES: usize = size_of::<Record>();
const STRING_STRUCT_BYTES: usize = size_of::<String>();
const REJECTION_STRUCT_BYTES: usize = size_of::<Rejection>();

fn to_usize(value: u32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

fn check_len(field: &'static str, len: usize, max: usize) -> Result<(), EncodeError> {
    if len > max { Err(EncodeError::FieldTooLong { field, len, max }) } else { Ok(()) }
}

fn check_count(field: &'static str, count: usize, max: usize) -> Result<(), EncodeError> {
    if count > max { Err(EncodeError::TooMany { field, count, max }) } else { Ok(()) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RecordKind {
    #[default]
    Unspecified,
    Finding,
    Incident,
    Status,
    CaseFile,
    Unknown(u32),
}

impl RecordKind {
    #[must_use]
    pub fn code(self) -> u32 {
        match self {
            RecordKind::Unspecified => 0,
            RecordKind::Finding => 1,
            RecordKind::Incident => 2,
            RecordKind::Status => 3,
            RecordKind::CaseFile => 4,
            RecordKind::Unknown(code) => code,
        }
    }

    #[must_use]
    pub fn from_code(code: u32) -> Self {
        match code {
            0 => RecordKind::Unspecified,
            1 => RecordKind::Finding,
            2 => RecordKind::Incident,
            3 => RecordKind::Status,
            4 => RecordKind::CaseFile,
            other => RecordKind::Unknown(other),
        }
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            RecordKind::Unspecified => "unspecified",
            RecordKind::Finding => "finding",
            RecordKind::Incident => "incident",
            RecordKind::Status => "status",
            RecordKind::CaseFile => "case_file",
            RecordKind::Unknown(_) => "unknown",
        }
    }

    #[must_use]
    pub fn is_sequenced(self) -> bool {
        matches!(self, RecordKind::Finding | RecordKind::Incident)
    }

    #[must_use]
    pub fn max_payload(self, limits: &Limits) -> usize {
        match self {
            RecordKind::CaseFile => to_usize(limits.max_case_file_bytes),
            _ => to_usize(limits.max_record_bytes),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Outcome {
    #[default]
    Unspecified,
    Accepted,
    Deferred,
    Rejected,
    Unknown(u32),
}

impl Outcome {
    #[must_use]
    pub fn code(self) -> u32 {
        match self {
            Outcome::Unspecified => 0,
            Outcome::Accepted => 1,
            Outcome::Deferred => 2,
            Outcome::Rejected => 3,
            Outcome::Unknown(code) => code,
        }
    }

    #[must_use]
    pub fn from_code(code: u32) -> Self {
        match code {
            0 => Outcome::Unspecified,
            1 => Outcome::Accepted,
            2 => Outcome::Deferred,
            3 => Outcome::Rejected,
            other => Outcome::Unknown(other),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ErrorCode {
    #[default]
    Unspecified,
    VersionUnsupported,
    Unauthenticated,
    Revoked,
    Expired,
    QuotaExceeded,
    RateLimited,
    Malformed,
    TooLarge,
    UnsupportedSchema,
    Busy,
    Internal,
    Unsupported,
    InvalidToken,
    Unknown(u32),
}

impl ErrorCode {
    #[must_use]
    pub fn code(self) -> u32 {
        match self {
            ErrorCode::Unspecified => 0,
            ErrorCode::VersionUnsupported => 1,
            ErrorCode::Unauthenticated => 2,
            ErrorCode::Revoked => 3,
            ErrorCode::Expired => 4,
            ErrorCode::QuotaExceeded => 5,
            ErrorCode::RateLimited => 6,
            ErrorCode::Malformed => 7,
            ErrorCode::TooLarge => 8,
            ErrorCode::UnsupportedSchema => 9,
            ErrorCode::Busy => 10,
            ErrorCode::Internal => 11,
            ErrorCode::Unsupported => 12,
            ErrorCode::InvalidToken => 13,
            ErrorCode::Unknown(code) => code,
        }
    }

    #[must_use]
    pub fn from_code(code: u32) -> Self {
        match code {
            0 => ErrorCode::Unspecified,
            1 => ErrorCode::VersionUnsupported,
            2 => ErrorCode::Unauthenticated,
            3 => ErrorCode::Revoked,
            4 => ErrorCode::Expired,
            5 => ErrorCode::QuotaExceeded,
            6 => ErrorCode::RateLimited,
            7 => ErrorCode::Malformed,
            8 => ErrorCode::TooLarge,
            9 => ErrorCode::UnsupportedSchema,
            10 => ErrorCode::Busy,
            11 => ErrorCode::Internal,
            12 => ErrorCode::Unsupported,
            13 => ErrorCode::InvalidToken,
            other => ErrorCode::Unknown(other),
        }
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            ErrorCode::Unspecified => "unspecified",
            ErrorCode::VersionUnsupported => "version_unsupported",
            ErrorCode::Unauthenticated => "unauthenticated",
            ErrorCode::Revoked => "revoked",
            ErrorCode::Expired => "expired",
            ErrorCode::QuotaExceeded => "quota_exceeded",
            ErrorCode::RateLimited => "rate_limited",
            ErrorCode::Malformed => "malformed",
            ErrorCode::TooLarge => "too_large",
            ErrorCode::UnsupportedSchema => "unsupported_schema",
            ErrorCode::Busy => "busy",
            ErrorCode::Internal => "internal",
            ErrorCode::Unsupported => "unsupported",
            ErrorCode::InvalidToken => "invalid_token",
            ErrorCode::Unknown(_) => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SpoolStats {
    pub pending_records: u64,
    pub pending_bytes: u64,
    pub dropped_records: u64,
    pub dropped_bytes: u64,
    pub oldest_pending_ms: u64,
    pub rejected_records: u64,
}

impl SpoolStats {
    fn encode(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.uint(1, self.pending_records);
        w.uint(2, self.pending_bytes);
        w.uint(3, self.dropped_records);
        w.uint(4, self.dropped_bytes);
        w.uint(5, self.oldest_pending_ms);
        w.uint(6, self.rejected_records);
        w.into_bytes()
    }

    fn decode(data: &[u8]) -> Result<Self, DecodeError> {
        let mut out = SpoolStats::default();
        let mut reader = Reader::new(data);
        while let Some((field, value)) = reader.next_field()? {
            match field {
                1 => out.pending_records = value.uint64("spool.pending_records")?,
                2 => out.pending_bytes = value.uint64("spool.pending_bytes")?,
                3 => out.dropped_records = value.uint64("spool.dropped_records")?,
                4 => out.dropped_bytes = value.uint64("spool.dropped_bytes")?,
                5 => out.oldest_pending_ms = value.uint64("spool.oldest_pending_ms")?,
                6 => out.rejected_records = value.uint64("spool.rejected_records")?,
                _ => {}
            }
        }
        Ok(out)
    }
}

const NO_LIMITS: Limits = Limits {
    max_frame_bytes: 0,
    max_batch_records: 0,
    max_record_bytes: 0,
    max_case_file_bytes: 0,
};

fn encode_limits(limits: &Limits) -> Vec<u8> {
    let mut w = Writer::new();
    w.uint(1, u64::from(limits.max_frame_bytes));
    w.uint(2, u64::from(limits.max_batch_records));
    w.uint(3, u64::from(limits.max_record_bytes));
    w.uint(4, u64::from(limits.max_case_file_bytes));
    w.into_bytes()
}

fn decode_limits(data: &[u8]) -> Result<Limits, DecodeError> {
    let mut out = NO_LIMITS;
    let mut reader = Reader::new(data);
    while let Some((field, value)) = reader.next_field()? {
        match field {
            1 => out.max_frame_bytes = value.uint32("limits.max_frame_bytes")?,
            2 => out.max_batch_records = value.uint32("limits.max_batch_records")?,
            3 => out.max_record_bytes = value.uint32("limits.max_record_bytes")?,
            4 => out.max_case_file_bytes = value.uint32("limits.max_case_file_bytes")?,
            _ => {}
        }
    }
    Ok(out)
}

fn decode_pair(data: &[u8], budget: &mut Budget) -> Result<(String, String), DecodeError> {
    let mut key = String::new();
    let mut text = String::new();
    let mut reader = Reader::new(data);
    while let Some((field, value)) = reader.next_field()? {
        match field {
            1 => key = value.string("resource.key", MAX_RESOURCE_KEY_LEN, budget)?,
            2 => text = value.string("resource.value", MAX_RESOURCE_VALUE_LEN, budget)?,
            _ => {}
        }
    }
    Ok((key, text))
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Hello {
    pub protocol_min: u32,
    pub protocol_max: u32,
    pub agent_version: String,
    pub boot_id: String,
    pub sent_at_ms: u64,
    pub resource: BTreeMap<String, String>,
    pub capabilities: Vec<String>,
    pub spool: SpoolStats,
}

impl Hello {
    fn validate(&self) -> Result<(), EncodeError> {
        check_len("agent_version", self.agent_version.len(), MAX_VERSION_LEN)?;
        check_len("boot_id", self.boot_id.len(), MAX_BOOT_ID_LEN)?;
        check_count("resource", self.resource.len(), MAX_RESOURCE_ENTRIES)?;
        for (key, value) in &self.resource {
            check_len("resource.key", key.len(), MAX_RESOURCE_KEY_LEN)?;
            check_len("resource.value", value.len(), MAX_RESOURCE_VALUE_LEN)?;
        }
        check_count("capabilities", self.capabilities.len(), MAX_CAPABILITIES)?;
        for capability in &self.capabilities {
            check_len("capabilities", capability.len(), MAX_CAPABILITY_LEN)?;
        }
        Ok(())
    }

    fn encode(&self, w: &mut Writer) {
        w.uint(1, u64::from(self.protocol_min));
        w.uint(2, u64::from(self.protocol_max));
        w.string(3, &self.agent_version);
        w.string(4, &self.boot_id);
        w.uint(5, self.sent_at_ms);
        for (key, value) in &self.resource {
            let mut pair = Writer::new();
            pair.string(1, key);
            pair.string(2, value);
            w.element(6, &pair.into_bytes());
        }
        for capability in &self.capabilities {
            w.element(7, capability.as_bytes());
        }
        if self.spool != SpoolStats::default() {
            w.element(8, &self.spool.encode());
        }
    }

    fn decode(data: &[u8], budget: &mut Budget) -> Result<Self, DecodeError> {
        let mut out = Hello::default();
        let mut reader = Reader::new(data);
        while let Some((field, value)) = reader.next_field()? {
            match field {
                1 => out.protocol_min = value.uint32("protocol_min")?,
                2 => out.protocol_max = value.uint32("protocol_max")?,
                3 => out.agent_version = value.string("agent_version", MAX_VERSION_LEN, budget)?,
                4 => out.boot_id = value.string("boot_id", MAX_BOOT_ID_LEN, budget)?,
                5 => out.sent_at_ms = value.uint64("sent_at_ms")?,
                6 => {
                    if out.resource.len() >= MAX_RESOURCE_ENTRIES {
                        return Err(DecodeError::TooMany {
                            field: "resource",
                            max: MAX_RESOURCE_ENTRIES,
                        });
                    }
                    budget.charge(2 * STRING_STRUCT_BYTES)?;
                    let (key, text) = decode_pair(value.slice("resource")?, budget)?;
                    out.resource.insert(key, text);
                }
                7 => {
                    if out.capabilities.len() >= MAX_CAPABILITIES {
                        return Err(DecodeError::TooMany {
                            field: "capabilities",
                            max: MAX_CAPABILITIES,
                        });
                    }
                    budget.charge(STRING_STRUCT_BYTES)?;
                    out.capabilities.push(value.string(
                        "capabilities",
                        MAX_CAPABILITY_LEN,
                        budget,
                    )?);
                }
                8 => out.spool = SpoolStats::decode(value.slice("spool")?)?,
                _ => {}
            }
        }
        Ok(out)
    }

    fn charged(&self) -> usize {
        let resource: usize = self
            .resource
            .iter()
            .map(|(key, value)| key.len() + value.len() + 2 * STRING_STRUCT_BYTES)
            .sum();
        let capabilities: usize =
            self.capabilities.iter().map(|text| text.len() + STRING_STRUCT_BYTES).sum();
        self.agent_version.len() + self.boot_id.len() + resource + capabilities
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Welcome {
    pub protocol: u32,
    pub hub_version: String,
    pub session_id: u64,
    pub server_time_ms: u64,
    pub limits: Limits,
    pub window: u32,
    pub keepalive_ms: u32,
    pub renew_recommended: bool,
}

impl Welcome {
    fn validate(&self) -> Result<(), EncodeError> {
        check_len("hub_version", self.hub_version.len(), MAX_VERSION_LEN)
    }

    fn encode(&self, w: &mut Writer) {
        w.uint(1, u64::from(self.protocol));
        w.string(2, &self.hub_version);
        w.uint(3, self.session_id);
        w.uint(4, self.server_time_ms);
        if self.limits != NO_LIMITS {
            w.element(5, &encode_limits(&self.limits));
        }
        w.uint(6, u64::from(self.window));
        w.uint(7, u64::from(self.keepalive_ms));
        w.boolean(8, self.renew_recommended);
    }

    fn decode(data: &[u8], budget: &mut Budget) -> Result<Self, DecodeError> {
        let mut out = Welcome { limits: NO_LIMITS, ..Welcome::default() };
        let mut reader = Reader::new(data);
        while let Some((field, value)) = reader.next_field()? {
            match field {
                1 => out.protocol = value.uint32("protocol")?,
                2 => out.hub_version = value.string("hub_version", MAX_VERSION_LEN, budget)?,
                3 => out.session_id = value.uint64("session_id")?,
                4 => out.server_time_ms = value.uint64("server_time_ms")?,
                5 => out.limits = decode_limits(value.slice("limits")?)?,
                6 => out.window = value.uint32("window")?,
                7 => out.keepalive_ms = value.uint32("keepalive_ms")?,
                8 => out.renew_recommended = value.boolean("renew_recommended")?,
                _ => {}
            }
        }
        Ok(out)
    }

    fn charged(&self) -> usize {
        self.hub_version.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ErrorFrame {
    pub code: ErrorCode,
    pub message: String,
    pub retry_after_ms: u32,
    pub supported_min: u32,
    pub supported_max: u32,
    pub fatal: bool,
}

impl ErrorFrame {
    #[must_use]
    pub fn new(code: ErrorCode, message: &str, fatal: bool) -> Self {
        let message: String = message.chars().take(MAX_MESSAGE_LEN / 4).collect();
        Self { code, message, fatal, ..Self::default() }
    }

    fn validate(&self) -> Result<(), EncodeError> {
        check_len("message", self.message.len(), MAX_MESSAGE_LEN)
    }

    fn encode(&self, w: &mut Writer) {
        w.uint(1, u64::from(self.code.code()));
        w.string(2, &self.message);
        w.uint(3, u64::from(self.retry_after_ms));
        w.uint(4, u64::from(self.supported_min));
        w.uint(5, u64::from(self.supported_max));
        w.boolean(6, self.fatal);
    }

    fn decode(data: &[u8], budget: &mut Budget) -> Result<Self, DecodeError> {
        let mut out = ErrorFrame::default();
        let mut reader = Reader::new(data);
        while let Some((field, value)) = reader.next_field()? {
            match field {
                1 => out.code = ErrorCode::from_code(value.uint32("code")?),
                2 => out.message = value.string("message", MAX_MESSAGE_LEN, budget)?,
                3 => out.retry_after_ms = value.uint32("retry_after_ms")?,
                4 => out.supported_min = value.uint32("supported_min")?,
                5 => out.supported_max = value.uint32("supported_max")?,
                6 => out.fatal = value.boolean("fatal")?,
                _ => {}
            }
        }
        Ok(out)
    }

    fn charged(&self) -> usize {
        self.message.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Record {
    pub kind: RecordKind,
    pub schema: u32,
    pub boot_id: String,
    pub seq: u64,
    pub at_ms: u64,
    pub content_type: String,
    pub payload: Vec<u8>,
    pub id: String,
}

impl Record {
    #[must_use]
    pub fn encoded_size_bound(&self) -> usize {
        RECORD_FIXED_OVERHEAD
            + self.boot_id.len()
            + self.content_type.len()
            + self.payload.len()
            + self.id.len()
    }

    fn validate(&self, limits: &Limits) -> Result<(), EncodeError> {
        check_len("record.boot_id", self.boot_id.len(), MAX_BOOT_ID_LEN)?;
        check_len("record.content_type", self.content_type.len(), MAX_CONTENT_TYPE_LEN)?;
        check_len("record.id", self.id.len(), MAX_ID_LEN)?;
        check_len("record.payload", self.payload.len(), self.kind.max_payload(limits))
    }

    fn encode(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.uint(1, u64::from(self.kind.code()));
        w.uint(2, u64::from(self.schema));
        w.string(3, &self.boot_id);
        w.uint(4, self.seq);
        w.uint(5, self.at_ms);
        w.string(6, &self.content_type);
        w.bytes(7, &self.payload);
        w.string(8, &self.id);
        w.into_bytes()
    }

    fn decode(data: &[u8], limits: &Limits, budget: &mut Budget) -> Result<Self, DecodeError> {
        let mut out = Record::default();
        let mut payload: &[u8] = &[];
        let mut reader = Reader::new(data);
        while let Some((field, value)) = reader.next_field()? {
            match field {
                1 => out.kind = RecordKind::from_code(value.uint32("record.kind")?),
                2 => out.schema = value.uint32("record.schema")?,
                3 => out.boot_id = value.string("record.boot_id", MAX_BOOT_ID_LEN, budget)?,
                4 => out.seq = value.uint64("record.seq")?,
                5 => out.at_ms = value.uint64("record.at_ms")?,
                6 => {
                    out.content_type =
                        value.string("record.content_type", MAX_CONTENT_TYPE_LEN, budget)?;
                }
                7 => payload = value.slice("record.payload")?,
                8 => out.id = value.string("record.id", MAX_ID_LEN, budget)?,
                _ => {}
            }
        }
        let max = out.kind.max_payload(limits);
        if payload.len() > max {
            return Err(DecodeError::FieldTooLong {
                field: "record.payload",
                len: payload.len(),
                max,
            });
        }
        budget.charge(payload.len())?;
        out.payload = payload.to_vec();
        Ok(out)
    }

    fn charged(&self) -> usize {
        RECORD_STRUCT_BYTES
            + self.boot_id.len()
            + self.content_type.len()
            + self.payload.len()
            + self.id.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Batch {
    pub batch_id: u64,
    pub records: Vec<Record>,
    pub spool: SpoolStats,
}

impl Batch {
    fn validate(&self, limits: &Limits) -> Result<(), EncodeError> {
        check_count("records", self.records.len(), to_usize(limits.max_batch_records))?;
        self.records.iter().try_for_each(|record| record.validate(limits))
    }

    fn encode(&self, w: &mut Writer) {
        w.uint(1, self.batch_id);
        for record in &self.records {
            w.element(2, &record.encode());
        }
        if self.spool != SpoolStats::default() {
            w.element(3, &self.spool.encode());
        }
    }

    fn decode(data: &[u8], limits: &Limits, budget: &mut Budget) -> Result<Self, DecodeError> {
        let mut out = Batch::default();
        let max_records = to_usize(limits.max_batch_records);
        let mut reader = Reader::new(data);
        while let Some((field, value)) = reader.next_field()? {
            match field {
                1 => out.batch_id = value.uint64("batch_id")?,
                2 => {
                    if out.records.len() >= max_records {
                        return Err(DecodeError::TooMany { field: "records", max: max_records });
                    }
                    budget.charge(RECORD_STRUCT_BYTES)?;
                    out.records.push(Record::decode(value.slice("records")?, limits, budget)?);
                }
                3 => out.spool = SpoolStats::decode(value.slice("spool")?)?,
                _ => {}
            }
        }
        Ok(out)
    }

    fn charged(&self) -> usize {
        self.records.iter().map(Record::charged).sum()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rejection {
    pub index: u32,
    pub code: ErrorCode,
}

impl Rejection {
    fn encode(self) -> Vec<u8> {
        let mut w = Writer::new();
        w.uint(1, u64::from(self.index));
        w.uint(2, u64::from(self.code.code()));
        w.into_bytes()
    }

    fn decode(data: &[u8]) -> Result<Self, DecodeError> {
        let mut out = Rejection::default();
        let mut reader = Reader::new(data);
        while let Some((field, value)) = reader.next_field()? {
            match field {
                1 => out.index = value.uint32("rejected.index")?,
                2 => out.code = ErrorCode::from_code(value.uint32("rejected.code")?),
                _ => {}
            }
        }
        Ok(out)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ack {
    pub batch_id: u64,
    pub outcome: Outcome,
    pub accepted: u32,
    pub duplicates: u32,
    pub rejected: Vec<Rejection>,
    pub retry_after_ms: u32,
    pub window: u32,
}

impl Ack {
    fn validate(&self, limits: &Limits) -> Result<(), EncodeError> {
        check_count("rejected", self.rejected.len(), to_usize(limits.max_batch_records))
    }

    fn encode(&self, w: &mut Writer) {
        w.uint(1, self.batch_id);
        w.uint(2, u64::from(self.outcome.code()));
        w.uint(3, u64::from(self.accepted));
        w.uint(4, u64::from(self.duplicates));
        for rejection in &self.rejected {
            w.element(5, &rejection.encode());
        }
        w.uint(6, u64::from(self.retry_after_ms));
        w.uint(7, u64::from(self.window));
    }

    fn decode(data: &[u8], limits: &Limits, budget: &mut Budget) -> Result<Self, DecodeError> {
        let mut out = Ack::default();
        let max_rejected = to_usize(limits.max_batch_records);
        let mut reader = Reader::new(data);
        while let Some((field, value)) = reader.next_field()? {
            match field {
                1 => out.batch_id = value.uint64("batch_id")?,
                2 => out.outcome = Outcome::from_code(value.uint32("outcome")?),
                3 => out.accepted = value.uint32("accepted")?,
                4 => out.duplicates = value.uint32("duplicates")?,
                5 => {
                    if out.rejected.len() >= max_rejected {
                        return Err(DecodeError::TooMany { field: "rejected", max: max_rejected });
                    }
                    budget.charge(REJECTION_STRUCT_BYTES)?;
                    out.rejected.push(Rejection::decode(value.slice("rejected")?)?);
                }
                6 => out.retry_after_ms = value.uint32("retry_after_ms")?,
                7 => out.window = value.uint32("window")?,
                _ => {}
            }
        }
        Ok(out)
    }

    fn charged(&self) -> usize {
        self.rejected.len() * REJECTION_STRUCT_BYTES
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Heartbeat {
    pub nonce: u64,
}

impl Heartbeat {
    fn encode(self, w: &mut Writer) {
        w.uint(1, self.nonce);
    }

    fn decode(data: &[u8]) -> Result<Self, DecodeError> {
        let mut out = Heartbeat::default();
        let mut reader = Reader::new(data);
        while let Some((field, value)) = reader.next_field()? {
            if field == 1 {
                out.nonce = value.uint64("nonce")?;
            }
        }
        Ok(out)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Goodbye {
    pub reason: String,
}

impl Goodbye {
    fn validate(&self) -> Result<(), EncodeError> {
        check_len("reason", self.reason.len(), MAX_REASON_LEN)
    }

    fn encode(&self, w: &mut Writer) {
        w.string(1, &self.reason);
    }

    fn decode(data: &[u8], budget: &mut Budget) -> Result<Self, DecodeError> {
        let mut out = Goodbye::default();
        let mut reader = Reader::new(data);
        while let Some((field, value)) = reader.next_field()? {
            if field == 1 {
                out.reason = value.string("reason", MAX_REASON_LEN, budget)?;
            }
        }
        Ok(out)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RenewRequest {
    pub public_key: Vec<u8>,
    pub proof: Vec<u8>,
}

impl RenewRequest {
    fn validate(&self) -> Result<(), EncodeError> {
        check_len("public_key", self.public_key.len(), MAX_KEY_MATERIAL_LEN)?;
        check_len("proof", self.proof.len(), MAX_KEY_MATERIAL_LEN)
    }

    fn encode(&self, w: &mut Writer) {
        w.bytes(1, &self.public_key);
        w.bytes(2, &self.proof);
    }

    fn decode(data: &[u8], budget: &mut Budget) -> Result<Self, DecodeError> {
        let mut out = RenewRequest::default();
        let mut reader = Reader::new(data);
        while let Some((field, value)) = reader.next_field()? {
            match field {
                1 => out.public_key = value.bytes("public_key", MAX_KEY_MATERIAL_LEN, budget)?,
                2 => out.proof = value.bytes("proof", MAX_KEY_MATERIAL_LEN, budget)?,
                _ => {}
            }
        }
        Ok(out)
    }

    fn charged(&self) -> usize {
        self.public_key.len() + self.proof.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RenewResponse {
    pub certificate: Vec<u8>,
    pub not_after_ms: u64,
    pub renew_after_ms: u64,
}

impl RenewResponse {
    fn validate(&self) -> Result<(), EncodeError> {
        check_len("certificate", self.certificate.len(), MAX_CERTIFICATE_LEN)
    }

    fn encode(&self, w: &mut Writer) {
        w.bytes(1, &self.certificate);
        w.uint(2, self.not_after_ms);
        w.uint(3, self.renew_after_ms);
    }

    fn decode(data: &[u8], budget: &mut Budget) -> Result<Self, DecodeError> {
        let mut out = RenewResponse::default();
        let mut reader = Reader::new(data);
        while let Some((field, value)) = reader.next_field()? {
            match field {
                1 => out.certificate = value.bytes("certificate", MAX_CERTIFICATE_LEN, budget)?,
                2 => out.not_after_ms = value.uint64("not_after_ms")?,
                3 => out.renew_after_ms = value.uint64("renew_after_ms")?,
                _ => {}
            }
        }
        Ok(out)
    }

    fn charged(&self) -> usize {
        self.certificate.len()
    }
}

#[derive(Clone, PartialEq, Eq, Default)]
pub struct EnrollRequest {
    pub token: Vec<u8>,
    pub public_key: Vec<u8>,
    pub proof: Vec<u8>,
    pub agent_version: String,
    pub display_name: String,
}

impl fmt::Debug for EnrollRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EnrollRequest")
            .field("token", &format_args!("<{} bytes withheld>", self.token.len()))
            .field("public_key_bytes", &self.public_key.len())
            .field("proof_bytes", &self.proof.len())
            .field("agent_version", &self.agent_version)
            .field("display_name", &self.display_name)
            .finish()
    }
}

impl EnrollRequest {
    fn validate(&self) -> Result<(), EncodeError> {
        check_len("token", self.token.len(), MAX_TOKEN_LEN)?;
        check_len("public_key", self.public_key.len(), MAX_KEY_MATERIAL_LEN)?;
        check_len("proof", self.proof.len(), MAX_KEY_MATERIAL_LEN)?;
        check_len("agent_version", self.agent_version.len(), MAX_VERSION_LEN)?;
        check_len("display_name", self.display_name.len(), MAX_NAME_LEN)
    }

    fn encode(&self, w: &mut Writer) {
        w.bytes(1, &self.token);
        w.bytes(2, &self.public_key);
        w.bytes(3, &self.proof);
        w.string(4, &self.agent_version);
        w.string(5, &self.display_name);
    }

    fn decode(data: &[u8], budget: &mut Budget) -> Result<Self, DecodeError> {
        let mut out = EnrollRequest::default();
        let mut reader = Reader::new(data);
        while let Some((field, value)) = reader.next_field()? {
            match field {
                1 => out.token = value.bytes("token", MAX_TOKEN_LEN, budget)?,
                2 => out.public_key = value.bytes("public_key", MAX_KEY_MATERIAL_LEN, budget)?,
                3 => out.proof = value.bytes("proof", MAX_KEY_MATERIAL_LEN, budget)?,
                4 => out.agent_version = value.string("agent_version", MAX_VERSION_LEN, budget)?,
                5 => out.display_name = value.string("display_name", MAX_NAME_LEN, budget)?,
                _ => {}
            }
        }
        Ok(out)
    }

    fn charged(&self) -> usize {
        self.token.len()
            + self.public_key.len()
            + self.proof.len()
            + self.agent_version.len()
            + self.display_name.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EnrollResponse {
    pub certificate: Vec<u8>,
    pub ca_certificate: Vec<u8>,
    pub host_id: String,
    pub tenant: String,
    pub not_after_ms: u64,
    pub renew_after_ms: u64,
}

impl EnrollResponse {
    fn validate(&self) -> Result<(), EncodeError> {
        check_len("certificate", self.certificate.len(), MAX_CERTIFICATE_LEN)?;
        check_len("ca_certificate", self.ca_certificate.len(), MAX_CERTIFICATE_LEN)?;
        check_len("host_id", self.host_id.len(), MAX_NAME_LEN)?;
        check_len("tenant", self.tenant.len(), MAX_NAME_LEN)
    }

    fn encode(&self, w: &mut Writer) {
        w.bytes(1, &self.certificate);
        w.bytes(2, &self.ca_certificate);
        w.string(3, &self.host_id);
        w.string(4, &self.tenant);
        w.uint(5, self.not_after_ms);
        w.uint(6, self.renew_after_ms);
    }

    fn decode(data: &[u8], budget: &mut Budget) -> Result<Self, DecodeError> {
        let mut out = EnrollResponse::default();
        let mut reader = Reader::new(data);
        while let Some((field, value)) = reader.next_field()? {
            match field {
                1 => out.certificate = value.bytes("certificate", MAX_CERTIFICATE_LEN, budget)?,
                2 => {
                    out.ca_certificate =
                        value.bytes("ca_certificate", MAX_CERTIFICATE_LEN, budget)?;
                }
                3 => out.host_id = value.string("host_id", MAX_NAME_LEN, budget)?,
                4 => out.tenant = value.string("tenant", MAX_NAME_LEN, budget)?,
                5 => out.not_after_ms = value.uint64("not_after_ms")?,
                6 => out.renew_after_ms = value.uint64("renew_after_ms")?,
                _ => {}
            }
        }
        Ok(out)
    }

    fn charged(&self) -> usize {
        self.certificate.len() + self.ca_certificate.len() + self.host_id.len() + self.tenant.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Hello(Hello),
    Welcome(Welcome),
    Error(ErrorFrame),
    Batch(Batch),
    Ack(Ack),
    Ping(Heartbeat),
    Pong(Heartbeat),
    Goodbye(Goodbye),
    RenewRequest(RenewRequest),
    RenewResponse(RenewResponse),
    EnrollRequest(EnrollRequest),
    EnrollResponse(EnrollResponse),
}

impl Message {
    #[must_use]
    pub fn frame_type(&self) -> FrameType {
        match self {
            Message::Hello(_) => FrameType::Hello,
            Message::Welcome(_) => FrameType::Welcome,
            Message::Error(_) => FrameType::Error,
            Message::Batch(_) => FrameType::Batch,
            Message::Ack(_) => FrameType::Ack,
            Message::Ping(_) => FrameType::Ping,
            Message::Pong(_) => FrameType::Pong,
            Message::Goodbye(_) => FrameType::Goodbye,
            Message::RenewRequest(_) => FrameType::RenewRequest,
            Message::RenewResponse(_) => FrameType::RenewResponse,
            Message::EnrollRequest(_) => FrameType::EnrollRequest,
            Message::EnrollResponse(_) => FrameType::EnrollResponse,
        }
    }

    fn validate(&self, limits: &Limits) -> Result<(), EncodeError> {
        match self {
            Message::Hello(message) => message.validate(),
            Message::Welcome(message) => message.validate(),
            Message::Error(message) => message.validate(),
            Message::Batch(message) => message.validate(limits),
            Message::Ack(message) => message.validate(limits),
            Message::Goodbye(message) => message.validate(),
            Message::RenewRequest(message) => message.validate(),
            Message::RenewResponse(message) => message.validate(),
            Message::EnrollRequest(message) => message.validate(),
            Message::EnrollResponse(message) => message.validate(),
            Message::Ping(_) | Message::Pong(_) => Ok(()),
        }
    }

    pub fn encode_payload(&self, limits: &Limits) -> Result<Vec<u8>, EncodeError> {
        self.validate(limits)?;
        let mut w = Writer::new();
        match self {
            Message::Hello(message) => message.encode(&mut w),
            Message::Welcome(message) => message.encode(&mut w),
            Message::Error(message) => message.encode(&mut w),
            Message::Batch(message) => message.encode(&mut w),
            Message::Ack(message) => message.encode(&mut w),
            Message::Ping(message) | Message::Pong(message) => message.encode(&mut w),
            Message::Goodbye(message) => message.encode(&mut w),
            Message::RenewRequest(message) => message.encode(&mut w),
            Message::RenewResponse(message) => message.encode(&mut w),
            Message::EnrollRequest(message) => message.encode(&mut w),
            Message::EnrollResponse(message) => message.encode(&mut w),
        }
        let payload = w.into_bytes();
        let frame_type = self.frame_type();
        let max = frame_type.max_payload(limits);
        if payload.len() > to_usize(max) {
            return Err(EncodeError::PayloadTooLarge {
                frame_type: frame_type.name(),
                len: payload.len(),
                max,
            });
        }
        Ok(payload)
    }

    pub fn encode(&self, limits: &Limits) -> Result<Vec<u8>, EncodeError> {
        let payload = self.encode_payload(limits)?;
        let frame_type = self.frame_type();
        let length = u32::try_from(payload.len()).map_err(|_| EncodeError::PayloadTooLarge {
            frame_type: frame_type.name(),
            len: payload.len(),
            max: u32::MAX,
        })?;
        let mut out = Vec::with_capacity(FRAME_HEADER_LEN + payload.len());
        out.extend_from_slice(&FrameHeader::new(frame_type, length).encode());
        out.extend_from_slice(&payload);
        Ok(out)
    }

    pub fn decode(
        frame_type: FrameType,
        payload: &[u8],
        limits: &Limits,
    ) -> Result<Message, DecodeError> {
        let max = frame_type.max_payload(limits);
        if payload.len() > to_usize(max) {
            return Err(DecodeError::FrameTooLarge {
                frame_type: frame_type.name(),
                len: u32::try_from(payload.len()).unwrap_or(u32::MAX),
                max,
            });
        }
        let mut budget = Budget::new(limits.decode_budget(payload.len()));
        let budget = &mut budget;
        match frame_type {
            FrameType::Hello => Hello::decode(payload, budget).map(Message::Hello),
            FrameType::Welcome => Welcome::decode(payload, budget).map(Message::Welcome),
            FrameType::Error => ErrorFrame::decode(payload, budget).map(Message::Error),
            FrameType::Batch => Batch::decode(payload, limits, budget).map(Message::Batch),
            FrameType::Ack => Ack::decode(payload, limits, budget).map(Message::Ack),
            FrameType::Ping => Heartbeat::decode(payload).map(Message::Ping),
            FrameType::Pong => Heartbeat::decode(payload).map(Message::Pong),
            FrameType::Goodbye => Goodbye::decode(payload, budget).map(Message::Goodbye),
            FrameType::RenewRequest => {
                RenewRequest::decode(payload, budget).map(Message::RenewRequest)
            }
            FrameType::RenewResponse => {
                RenewResponse::decode(payload, budget).map(Message::RenewResponse)
            }
            FrameType::EnrollRequest => {
                EnrollRequest::decode(payload, budget).map(Message::EnrollRequest)
            }
            FrameType::EnrollResponse => {
                EnrollResponse::decode(payload, budget).map(Message::EnrollResponse)
            }
        }
    }

    #[must_use]
    pub fn charged_bytes(&self) -> usize {
        match self {
            Message::Hello(message) => message.charged(),
            Message::Welcome(message) => message.charged(),
            Message::Error(message) => message.charged(),
            Message::Batch(message) => message.charged(),
            Message::Ack(message) => message.charged(),
            Message::Goodbye(message) => message.reason.len(),
            Message::RenewRequest(message) => message.charged(),
            Message::RenewResponse(message) => message.charged(),
            Message::EnrollRequest(message) => message.charged(),
            Message::EnrollResponse(message) => message.charged(),
            Message::Ping(_) | Message::Pong(_) => 0,
        }
    }
}
