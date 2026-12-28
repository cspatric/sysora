use std::fs;
use std::path::{Path, PathBuf};

use crate::error::AuditError;

pub(crate) const STATE_FILE: &str = "chain.state";
pub(crate) const HEAD_FILE: &str = "head.json";
pub(crate) const LOCK_FILE: &str = "chain.lock";

const SEGMENT_PREFIX: &str = "segment-";
const SEGMENT_SUFFIX: &str = ".jsonl";

pub(crate) fn segment_name(number: u32) -> String {
    format!("{SEGMENT_PREFIX}{number:06}{SEGMENT_SUFFIX}")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SegmentFile {
    pub number: u32,
    pub path: PathBuf,
}

#[derive(Debug, Default)]
pub(crate) struct Listing {
    pub segments: Vec<SegmentFile>,
    pub strays: Vec<String>,
}

fn parse_segment_number(name: &str) -> Option<u32> {
    let digits = name.strip_prefix(SEGMENT_PREFIX)?.strip_suffix(SEGMENT_SUFFIX)?;
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let number: u32 = digits.parse().ok()?;
    (number > 0 && segment_name(number) == name).then_some(number)
}

pub(crate) fn list_segments(dir: &Path) -> Result<Listing, AuditError> {
    let entries = fs::read_dir(dir).map_err(|source| AuditError::read(dir, source))?;
    let mut listing = Listing::default();
    for entry in entries {
        let entry = entry.map_err(|source| AuditError::read(dir, source))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !(name.starts_with(SEGMENT_PREFIX) && name.ends_with(SEGMENT_SUFFIX)) {
            continue;
        }
        match parse_segment_number(&name) {
            Some(number) => listing.segments.push(SegmentFile { number, path: entry.path() }),
            None => listing.strays.push(name),
        }
    }
    listing.segments.sort_by_key(|segment| segment.number);
    listing.strays.sort();
    Ok(listing)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{list_segments, parse_segment_number, segment_name};

    #[test]
    fn names_are_zero_padded_and_parse_back() {
        assert_eq!(segment_name(1), "segment-000001.jsonl");
        assert_eq!(segment_name(1_234_567), "segment-1234567.jsonl");
        assert_eq!(parse_segment_number("segment-000042.jsonl"), Some(42));
        assert_eq!(parse_segment_number(&segment_name(1_234_567)), Some(1_234_567));
    }

    #[test]
    fn lookalikes_are_not_segments() {
        for name in [
            "segment-1.jsonl",
            "segment-0000001.jsonl",
            "segment-000000.jsonl",
            "segment-00000a.jsonl",
            "segment-000001.jsonl.bak",
            "segment-.jsonl",
            "head.json",
        ] {
            assert_eq!(parse_segment_number(name), None, "{name}");
        }
    }

    #[test]
    fn the_listing_is_sorted_and_reports_strays() {
        let directory = tempfile::tempdir().unwrap();
        for name in ["segment-000003.jsonl", "segment-000001.jsonl", "segment-2.jsonl", "head.json"]
        {
            fs::write(directory.path().join(name), "").unwrap();
        }
        let listing = list_segments(directory.path()).unwrap();
        let numbers: Vec<u32> = listing.segments.iter().map(|segment| segment.number).collect();
        assert_eq!(numbers, [1, 3]);
        assert_eq!(listing.strays, ["segment-2.jsonl"]);
    }
}
