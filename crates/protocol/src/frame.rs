use crate::error::DecodeError;
use crate::limits::{
    ACK_FRAME_BYTES, GOODBYE_FRAME_BYTES, HANDSHAKE_FRAME_BYTES, HEARTBEAT_FRAME_BYTES, Limits,
};

pub const FRAME_HEADER_LEN: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FrameType {
    Hello,
    Welcome,
    Error,
    Batch,
    Ack,
    Ping,
    Pong,
    Goodbye,
    RenewRequest,
    RenewResponse,
    EnrollRequest,
    EnrollResponse,
}

impl FrameType {
    pub const ALL: [FrameType; 12] = [
        FrameType::Hello,
        FrameType::Welcome,
        FrameType::Error,
        FrameType::Batch,
        FrameType::Ack,
        FrameType::Ping,
        FrameType::Pong,
        FrameType::Goodbye,
        FrameType::RenewRequest,
        FrameType::RenewResponse,
        FrameType::EnrollRequest,
        FrameType::EnrollResponse,
    ];

    #[must_use]
    pub fn code(self) -> u8 {
        match self {
            FrameType::Hello => 1,
            FrameType::Welcome => 2,
            FrameType::Error => 3,
            FrameType::Batch => 4,
            FrameType::Ack => 5,
            FrameType::Ping => 6,
            FrameType::Pong => 7,
            FrameType::Goodbye => 8,
            FrameType::RenewRequest => 9,
            FrameType::RenewResponse => 10,
            FrameType::EnrollRequest => 16,
            FrameType::EnrollResponse => 17,
        }
    }

    #[must_use]
    pub fn from_code(code: u8) -> Option<FrameType> {
        FrameType::ALL.into_iter().find(|frame_type| frame_type.code() == code)
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            FrameType::Hello => "hello",
            FrameType::Welcome => "welcome",
            FrameType::Error => "error",
            FrameType::Batch => "batch",
            FrameType::Ack => "ack",
            FrameType::Ping => "ping",
            FrameType::Pong => "pong",
            FrameType::Goodbye => "goodbye",
            FrameType::RenewRequest => "renew request",
            FrameType::RenewResponse => "renew response",
            FrameType::EnrollRequest => "enroll request",
            FrameType::EnrollResponse => "enroll response",
        }
    }

    #[must_use]
    pub fn max_payload(self, limits: &Limits) -> u32 {
        let cap = match self {
            FrameType::Batch => limits.max_frame_bytes,
            FrameType::Ack => ACK_FRAME_BYTES,
            FrameType::Ping | FrameType::Pong => HEARTBEAT_FRAME_BYTES,
            FrameType::Goodbye => GOODBYE_FRAME_BYTES,
            FrameType::Hello
            | FrameType::Welcome
            | FrameType::Error
            | FrameType::RenewRequest
            | FrameType::RenewResponse
            | FrameType::EnrollRequest
            | FrameType::EnrollResponse => HANDSHAKE_FRAME_BYTES,
        };
        cap.min(limits.max_frame_bytes)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    pub frame_type: u8,
    pub flags: u8,
    pub length: u32,
}

impl FrameHeader {
    #[must_use]
    pub fn new(frame_type: FrameType, length: u32) -> Self {
        Self { frame_type: frame_type.code(), flags: 0, length }
    }

    #[must_use]
    pub fn encode(self) -> [u8; FRAME_HEADER_LEN] {
        let length = self.length.to_be_bytes();
        [self.frame_type, self.flags, length[0], length[1], length[2], length[3]]
    }

    #[must_use]
    pub fn decode(bytes: [u8; FRAME_HEADER_LEN]) -> Self {
        Self {
            frame_type: bytes[0],
            flags: bytes[1],
            length: u32::from_be_bytes([bytes[2], bytes[3], bytes[4], bytes[5]]),
        }
    }

    pub fn validate(&self, limits: &Limits) -> Result<FrameType, DecodeError> {
        let frame_type = FrameType::from_code(self.frame_type)
            .ok_or(DecodeError::UnknownFrameType(self.frame_type))?;
        if self.flags != 0 {
            return Err(DecodeError::ReservedFlags(self.flags));
        }
        let max = frame_type.max_payload(limits);
        if self.length > max {
            return Err(DecodeError::FrameTooLarge {
                frame_type: frame_type.name(),
                len: self.length,
                max,
            });
        }
        Ok(frame_type)
    }
}
