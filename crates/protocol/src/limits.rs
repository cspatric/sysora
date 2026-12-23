use crate::error::LimitsError;

pub const HARD_MAX_FRAME_BYTES: u32 = 16 * 1024 * 1024;
pub const HARD_MAX_BATCH_RECORDS: u32 = 4096;
pub const HANDSHAKE_FRAME_BYTES: u32 = 16 * 1024;
pub const ACK_FRAME_BYTES: u32 = 64 * 1024;
pub const HEARTBEAT_FRAME_BYTES: u32 = 64;
pub const GOODBYE_FRAME_BYTES: u32 = 1024;
pub const RECORD_OVERHEAD_BYTES: u32 = 1024;
pub const DECODE_SLACK_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_frame_bytes: u32,
    pub max_batch_records: u32,
    pub max_record_bytes: u32,
    pub max_case_file_bytes: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_frame_bytes: 1024 * 1024,
            max_batch_records: 256,
            max_record_bytes: 64 * 1024,
            max_case_file_bytes: 512 * 1024,
        }
    }
}

impl Limits {
    pub const CEILING: Limits = Limits {
        max_frame_bytes: HARD_MAX_FRAME_BYTES,
        max_batch_records: HARD_MAX_BATCH_RECORDS,
        max_record_bytes: HARD_MAX_FRAME_BYTES - RECORD_OVERHEAD_BYTES,
        max_case_file_bytes: HARD_MAX_FRAME_BYTES - RECORD_OVERHEAD_BYTES,
    };

    pub fn validate(&self) -> Result<(), LimitsError> {
        let fields = [
            ("max_frame_bytes", self.max_frame_bytes, Self::CEILING.max_frame_bytes),
            ("max_batch_records", self.max_batch_records, Self::CEILING.max_batch_records),
            ("max_record_bytes", self.max_record_bytes, Self::CEILING.max_record_bytes),
            ("max_case_file_bytes", self.max_case_file_bytes, Self::CEILING.max_case_file_bytes),
        ];
        for (field, value, ceiling) in fields {
            if value == 0 {
                return Err(LimitsError::Zero { field });
            }
            if value > ceiling {
                return Err(LimitsError::AboveCeiling { field, value, ceiling });
            }
        }
        let largest = self.max_record_bytes.max(self.max_case_file_bytes);
        if largest.saturating_add(RECORD_OVERHEAD_BYTES) > self.max_frame_bytes {
            return Err(LimitsError::FrameTooSmall {
                max_frame_bytes: self.max_frame_bytes,
                record_bytes: largest,
            });
        }
        Ok(())
    }

    #[must_use]
    pub fn clamp_to(self, ceiling: Limits) -> Limits {
        Limits {
            max_frame_bytes: self.max_frame_bytes.min(ceiling.max_frame_bytes),
            max_batch_records: self.max_batch_records.min(ceiling.max_batch_records),
            max_record_bytes: self.max_record_bytes.min(ceiling.max_record_bytes),
            max_case_file_bytes: self.max_case_file_bytes.min(ceiling.max_case_file_bytes),
        }
    }

    #[must_use]
    pub fn decode_budget(&self, payload_len: usize) -> usize {
        let records = usize::try_from(self.max_batch_records).unwrap_or(usize::MAX);
        payload_len
            .saturating_add(records.saturating_mul(crate::message::RECORD_STRUCT_BYTES))
            .saturating_add(DECODE_SLACK_BYTES)
    }
}
