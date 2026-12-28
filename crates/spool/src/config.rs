use std::path::PathBuf;

use crate::error::SpoolError;

pub(crate) const SEGMENT_HEADER_BYTES: u64 = 16;
pub(crate) const FRAME_HEADER_BYTES: u64 = 16;
pub const MIN_SEGMENTS: u64 = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpoolConfig {
    pub dir: PathBuf,
    pub max_bytes: u64,
    pub max_records: u64,
    pub segment_bytes: u64,
    pub max_record_bytes: u32,
}

impl SpoolConfig {
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            max_bytes: 32 * 1024 * 1024,
            max_records: 100_000,
            segment_bytes: 1024 * 1024,
            max_record_bytes: 256 * 1024,
        }
    }

    pub fn validate(&self) -> Result<(), SpoolError> {
        if self.max_records < MIN_SEGMENTS {
            return Err(SpoolError::Config(format!("max_records must be at least {MIN_SEGMENTS}")));
        }
        if self.max_record_bytes == 0 {
            return Err(SpoolError::Config("max_record_bytes must not be zero".to_owned()));
        }
        let smallest = SEGMENT_HEADER_BYTES + FRAME_HEADER_BYTES + u64::from(self.max_record_bytes);
        if self.segment_bytes < smallest {
            return Err(SpoolError::Config(format!(
                "segment_bytes must be at least {smallest} to hold one record of max_record_bytes"
            )));
        }
        if self.max_bytes < self.segment_bytes.saturating_mul(MIN_SEGMENTS) {
            return Err(SpoolError::Config(format!(
                "max_bytes must be at least {MIN_SEGMENTS} times segment_bytes"
            )));
        }
        Ok(())
    }

    pub(crate) fn segment_records(&self) -> u64 {
        (self.max_records / MIN_SEGMENTS).max(1)
    }
}
