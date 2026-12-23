use std::path::Path;

use crate::digest::Tag;
use crate::entry::{Header, decode};
use crate::error::AuditError;
use crate::layout::{SegmentFile, list_segments};
use crate::lines::Line;
use crate::scan::{Located, SegmentReader};

#[derive(Debug)]
pub(crate) struct LastEntry {
    pub header: Header,
    pub mac: Tag,
    pub entry: String,
}

#[derive(Debug)]
pub(crate) struct Tail {
    pub active: SegmentFile,
    pub valid_len: u64,
    pub torn_bytes: u64,
    pub last: Option<LastEntry>,
}

struct Scanned {
    last: Option<(Vec<u8>, u64)>,
    valid_len: u64,
    torn: u64,
}

fn damaged(segment: &SegmentFile, line: u64, reason: impl Into<String>) -> AuditError {
    AuditError::Damaged {
        path: segment.path.clone(),
        segment: segment.number,
        line,
        reason: reason.into(),
    }
}

fn scan_segment(segment: &SegmentFile) -> Result<Scanned, AuditError> {
    let mut reader = SegmentReader::open(&segment.path)?;
    let mut scanned = Scanned { last: None, valid_len: 0, torn: 0 };
    while let Some(Located { number, offset, line }) = reader.next_line()? {
        match line {
            Line::Complete(bytes) => {
                let length = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
                scanned.valid_len = offset.saturating_add(length).saturating_add(1);
                scanned.last = Some((bytes, number));
            }
            Line::Torn(bytes) => scanned.torn = u64::try_from(bytes).unwrap_or(u64::MAX),
            Line::Oversized => {
                return Err(damaged(segment, number, "a line is longer than any entry"));
            }
        }
    }
    Ok(scanned)
}

pub(crate) fn find_tail(dir: &Path) -> Result<Option<Tail>, AuditError> {
    let segments = list_segments(dir)?.segments;
    let Some(active) = segments.last().cloned() else {
        return Ok(None);
    };
    for pair in segments.windows(2) {
        if pair[1].number != pair[0].number.saturating_add(1) {
            return Err(AuditError::Inconsistent {
                path: dir.to_path_buf(),
                reason: format!("segment {} is missing", pair[0].number.saturating_add(1)),
            });
        }
    }
    let scanned = scan_segment(&active)?;
    let mut tail = Tail {
        active: active.clone(),
        valid_len: scanned.valid_len,
        torn_bytes: scanned.torn,
        last: None,
    };
    let found = match scanned.last {
        Some((bytes, number)) => Some((bytes, number, active)),
        None => match segments.len().checked_sub(2).and_then(|index| segments.get(index)) {
            None => None,
            Some(previous) => {
                let before = scan_segment(previous)?;
                if before.torn > 0 {
                    return Err(damaged(
                        previous,
                        0,
                        "a segment that is followed by another ends in a partial line",
                    ));
                }
                let (bytes, number) = before.last.ok_or_else(|| {
                    damaged(previous, 0, "a segment that is followed by another holds no entries")
                })?;
                Some((bytes, number, previous.clone()))
            }
        },
    };
    if let Some((bytes, number, segment)) = found {
        let decoded =
            decode(&bytes).map_err(|error| damaged(&segment, number, error.to_string()))?;
        if decoded.header.segment != segment.number {
            return Err(damaged(&segment, number, "the last entry records another segment"));
        }
        tail.last = Some(LastEntry {
            header: decoded.header,
            mac: decoded.mac,
            entry: decoded.entry.to_owned(),
        });
    }
    Ok(Some(tail))
}
