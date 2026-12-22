use std::fmt;
use std::path::Path;
use std::str::FromStr;

use serde::Serialize;

use crate::digest::{Digest, Tag};
use crate::entry::{DecodeError, Decoded, SCHEMA, decode};
use crate::error::AuditError;
use crate::key::Key;
use crate::layout::{Listing, SegmentFile, list_segments};
use crate::lines::Line;
use crate::scan::{Located, SegmentReader};
use crate::state::{Head, read_head};

pub const DEFAULT_MAX_ADVANCE: u64 = 20_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BreakKind {
    Empty,
    MissingSegment,
    EmptySegment,
    TruncatedSegment,
    Oversized,
    Malformed,
    SchemaTooNew,
    ChainMismatch,
    SegmentMismatch,
    SequenceGap,
    SequenceRegress,
    PreviousMismatch,
    TagMismatch,
    GenesisMissing,
    HeadMismatch,
    AnchorMismatch,
    AdvanceTooLong,
}

impl BreakKind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::MissingSegment => "missing_segment",
            Self::EmptySegment => "empty_segment",
            Self::TruncatedSegment => "truncated_segment",
            Self::Oversized => "oversized",
            Self::Malformed => "malformed",
            Self::SchemaTooNew => "schema_too_new",
            Self::ChainMismatch => "chain_mismatch",
            Self::SegmentMismatch => "segment_mismatch",
            Self::SequenceGap => "sequence_gap",
            Self::SequenceRegress => "sequence_regress",
            Self::PreviousMismatch => "previous_mismatch",
            Self::TagMismatch => "tag_mismatch",
            Self::GenesisMissing => "genesis_missing",
            Self::HeadMismatch => "head_mismatch",
            Self::AnchorMismatch => "anchor_mismatch",
            Self::AdvanceTooLong => "advance_too_long",
        }
    }
}

impl fmt::Display for BreakKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Break {
    pub kind: BreakKind,
    pub segment: Option<u32>,
    pub line: Option<u64>,
    pub seq: Option<u64>,
    pub detail: String,
}

impl fmt::Display for Break {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.kind)?;
        if let Some(segment) = self.segment {
            write!(formatter, " at segment {segment}")?;
        }
        if let Some(line) = self.line {
            write!(formatter, " line {line}")?;
        }
        if let Some(seq) = self.seq {
            write!(formatter, " (sequence {seq})")?;
        }
        write!(formatter, ": {}", self.detail)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Warning {
    TornTail { segment: u32, bytes: usize },
    EmptyLastSegment { segment: u32 },
    Pruned { first_seq: u64, first_segment: u32 },
    NoHead,
    HeadBehind { head_seq: u64, last_seq: u64 },
    HeadPruned { head_seq: u64, first_seq: u64 },
    StrayFile { name: String },
}

impl fmt::Display for Warning {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TornTail { segment, bytes } => write!(
                formatter,
                "segment {segment} ends in {bytes} bytes of a partial entry, as after a crash"
            ),
            Self::EmptyLastSegment { segment } => {
                write!(formatter, "the last segment {segment} holds no entries yet")
            }
            Self::Pruned { first_seq, first_segment } => write!(
                formatter,
                "the log starts at sequence {first_seq} in segment {first_segment}, older entries were pruned"
            ),
            Self::NoHead => formatter.write_str(
                "there is no head file, a cut at the end of the log is not detected without --expect-head",
            ),
            Self::HeadBehind { head_seq, last_seq } => write!(
                formatter,
                "the head file records sequence {head_seq} but the log runs to {last_seq}"
            ),
            Self::HeadPruned { head_seq, first_seq } => write!(
                formatter,
                "the head file records sequence {head_seq}, before the first retained entry {first_seq}, so it was not checked"
            ),
            Self::StrayFile { name } => {
                write!(formatter, "{name} looks like a segment but is not named like one")
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HeadPoint {
    pub seq: u64,
    pub tag: Tag,
}

impl FromStr for HeadPoint {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (seq, tag) = text.split_once(':').ok_or_else(|| "expected SEQUENCE:TAG".to_owned())?;
        let seq = seq.parse::<u64>().map_err(|_| format!("`{seq}` is not a sequence number"))?;
        let tag = tag.parse::<Digest>().map_err(|error| error.to_string())?;
        Ok(Self { seq, tag })
    }
}

impl fmt::Display for HeadPoint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}:{}", self.seq, self.tag)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Outcome {
    Verified,
    Broken { first_break: Break },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Report {
    pub chain: Option<String>,
    pub segments: u32,
    pub entries: u64,
    pub first_seq: Option<u64>,
    pub last_seq: Option<u64>,
    pub head: Option<HeadPoint>,
    pub pruned_before: Option<u64>,
    pub warnings: Vec<Warning>,
    pub outcome: Outcome,
}

impl Report {
    pub fn is_verified(&self) -> bool {
        self.outcome == Outcome::Verified
    }

    pub fn first_break(&self) -> Option<&Break> {
        match &self.outcome {
            Outcome::Verified => None,
            Outcome::Broken { first_break } => Some(first_break),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifyOptions {
    pub require_genesis: bool,
    pub expect_head: Option<HeadPoint>,
    pub check_head_file: bool,
    pub max_advance: u64,
}

impl Default for VerifyOptions {
    fn default() -> Self {
        Self {
            require_genesis: false,
            expect_head: None,
            check_head_file: true,
            max_advance: DEFAULT_MAX_ADVANCE,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum KeyPlan<'a> {
    Root(&'a Key),
    From { seq: u64, key: &'a Key },
}

pub(crate) struct Checked {
    pub report: Report,
    pub first_checked: Option<u64>,
}

pub fn verify(dir: &Path, key: &Key, options: &VerifyOptions) -> Result<Report, AuditError> {
    verify_with(dir, KeyPlan::Root(key), options).map(|checked| checked.report)
}

pub(crate) fn verify_with(
    dir: &Path,
    plan: KeyPlan<'_>,
    options: &VerifyOptions,
) -> Result<Checked, AuditError> {
    let Listing { segments, strays } = list_segments(dir)?;
    let head_file = if options.check_head_file { Some(read_head(dir)) } else { None };
    let mut wanted = Vec::new();
    if let Some(anchor) = &options.expect_head {
        wanted.push(anchor.seq);
    }
    if let Some(Ok(Some(head))) = &head_file {
        wanted.push(head.seq);
    }
    let mut run = Run::new(plan, options, wanted);
    run.warnings.extend(strays.into_iter().map(|name| Warning::StrayFile { name }));
    let found = match run.walk(&segments)? {
        Some(found) => Some(found),
        None => run.check_tail(head_file)?,
    };
    let outcome = match found {
        Some(first_break) => Outcome::Broken { first_break },
        None => Outcome::Verified,
    };
    let count = u32::try_from(segments.len()).unwrap_or(u32::MAX);
    Ok(run.finish(count, outcome))
}

#[derive(Clone, Copy)]
struct Place {
    segment: u32,
    line: u64,
}

impl Place {
    fn broke(self, kind: BreakKind, seq: Option<u64>, detail: impl Into<String>) -> Break {
        Break {
            kind,
            segment: Some(self.segment),
            line: Some(self.line),
            seq,
            detail: detail.into(),
        }
    }
}

fn plain(kind: BreakKind, seq: Option<u64>, detail: impl Into<String>) -> Break {
    Break { kind, segment: None, line: None, seq, detail: detail.into() }
}

enum Start {
    Key(Key),
    Skip,
    TooFar,
}

struct Run<'a> {
    plan: KeyPlan<'a>,
    options: &'a VerifyOptions,
    wanted: Vec<u64>,
    captured: Vec<(u64, Tag)>,
    chain: Option<String>,
    expected: Option<u64>,
    previous: Option<Tag>,
    key: Option<Key>,
    entries: u64,
    first: Option<(u64, u32)>,
    first_checked: Option<u64>,
    last: Option<(u64, Tag)>,
    warnings: Vec<Warning>,
}

impl<'a> Run<'a> {
    fn new(plan: KeyPlan<'a>, options: &'a VerifyOptions, wanted: Vec<u64>) -> Self {
        Self {
            plan,
            options,
            wanted,
            captured: Vec::new(),
            chain: None,
            expected: None,
            previous: None,
            key: None,
            entries: 0,
            first: None,
            first_checked: None,
            last: None,
            warnings: Vec::new(),
        }
    }

    fn finish(mut self, segments: u32, outcome: Outcome) -> Checked {
        let pruned = self.first.filter(|(seq, _)| *seq > 0);
        if let Some((first_seq, first_segment)) = pruned {
            self.warnings.push(Warning::Pruned { first_seq, first_segment });
        }
        let report = Report {
            chain: self.chain,
            segments,
            entries: self.entries,
            first_seq: self.first.map(|(seq, _)| seq),
            last_seq: self.last.map(|(seq, _)| seq),
            head: self.last.map(|(seq, tag)| HeadPoint { seq, tag }),
            pruned_before: pruned.map(|(seq, _)| seq),
            warnings: self.warnings,
            outcome,
        };
        Checked { report, first_checked: self.first_checked }
    }

    fn walk(&mut self, segments: &[SegmentFile]) -> Result<Option<Break>, AuditError> {
        if segments.is_empty() {
            return Ok(Some(plain(BreakKind::Empty, None, "the directory holds no segment files")));
        }
        let mut previous_number: Option<u32> = None;
        for (index, segment) in segments.iter().enumerate() {
            if let Some(previous) = previous_number {
                let wanted = previous.saturating_add(1);
                if segment.number != wanted {
                    return Ok(Some(Break {
                        kind: BreakKind::MissingSegment,
                        segment: Some(wanted),
                        line: None,
                        seq: self.expected,
                        detail: format!("segment {} follows segment {previous}", segment.number),
                    }));
                }
            }
            previous_number = Some(segment.number);
            if let Some(found) = self.walk_segment(segment, index + 1 == segments.len())? {
                return Ok(Some(found));
            }
        }
        if self.entries == 0 {
            return Ok(Some(plain(BreakKind::Empty, None, "the segments hold no complete entry")));
        }
        Ok(None)
    }

    fn walk_segment(
        &mut self,
        segment: &SegmentFile,
        is_last: bool,
    ) -> Result<Option<Break>, AuditError> {
        let mut reader = SegmentReader::open(&segment.path)?;
        let mut complete = 0_u64;
        let mut torn = None;
        while let Some(Located { number, line, .. }) = reader.next_line()? {
            let place = Place { segment: segment.number, line: number };
            match line {
                Line::Complete(bytes) => {
                    if let Some(found) = self.check_line(place, &bytes) {
                        return Ok(Some(found));
                    }
                    complete += 1;
                }
                Line::Oversized => {
                    return Ok(Some(place.broke(
                        BreakKind::Oversized,
                        self.expected,
                        "the line is longer than any entry and was not read",
                    )));
                }
                Line::Torn(bytes) => {
                    torn = Some((place, bytes));
                    break;
                }
            }
        }
        match torn {
            Some((place, bytes)) if !is_last => Ok(Some(place.broke(
                BreakKind::TruncatedSegment,
                self.expected,
                format!(
                    "{bytes} bytes of a partial line end a segment that is followed by another"
                ),
            ))),
            Some((_, bytes)) => {
                self.warnings.push(Warning::TornTail { segment: segment.number, bytes });
                Ok(None)
            }
            None if complete == 0 && !is_last => Ok(Some(Break {
                kind: BreakKind::EmptySegment,
                segment: Some(segment.number),
                line: None,
                seq: self.expected,
                detail: "the segment holds no entries but another segment follows".to_owned(),
            })),
            None if complete == 0 => {
                self.warnings.push(Warning::EmptyLastSegment { segment: segment.number });
                Ok(None)
            }
            None => Ok(None),
        }
    }

    fn check_line(&mut self, place: Place, bytes: &[u8]) -> Option<Break> {
        let decoded = match decode(bytes) {
            Ok(decoded) => decoded,
            Err(error) => {
                let detail = match error {
                    DecodeError::Envelope(_) => "the line is not an audit envelope".to_owned(),
                    DecodeError::Header(_) => "the entry has no valid header".to_owned(),
                    DecodeError::Framing => error.to_string(),
                };
                return Some(place.broke(BreakKind::Malformed, self.expected, detail));
            }
        };
        if let Some(found) = self.check_header(place, &decoded) {
            return Some(found);
        }
        let seq = decoded.header.seq;
        if let Some(found) = self.check_tag(place, &decoded) {
            return Some(found);
        }
        if self.first.is_none() {
            self.first = Some((seq, place.segment));
        }
        if self.wanted.contains(&seq) {
            self.captured.push((seq, decoded.mac));
        }
        self.entries += 1;
        self.previous = Some(decoded.mac);
        self.expected = seq.checked_add(1);
        self.last = Some((seq, decoded.mac));
        None
    }

    fn check_header(&mut self, place: Place, decoded: &Decoded<'_>) -> Option<Break> {
        let header = &decoded.header;
        let seq = Some(header.seq);
        if header.schema > SCHEMA {
            return Some(place.broke(
                BreakKind::SchemaTooNew,
                seq,
                format!("schema {} is newer than {SCHEMA}", header.schema),
            ));
        }
        if header.schema != SCHEMA {
            return Some(place.broke(
                BreakKind::Malformed,
                seq,
                format!("schema {} is not a known schema", header.schema),
            ));
        }
        match &self.chain {
            None => self.chain = Some(header.chain.clone()),
            Some(chain) if *chain != header.chain => {
                return Some(place.broke(
                    BreakKind::ChainMismatch,
                    seq,
                    "the entry names another chain",
                ));
            }
            Some(_) => {}
        }
        if header.segment != place.segment {
            return Some(place.broke(
                BreakKind::SegmentMismatch,
                seq,
                format!(
                    "the entry records segment {} but sits in segment {}",
                    header.segment, place.segment
                ),
            ));
        }
        self.check_sequence(place, header.seq, &header.prev)
    }

    fn check_sequence(&self, place: Place, seq: u64, prev: &Tag) -> Option<Break> {
        let Some(expected) = self.expected else {
            if seq == 0 && !prev.is_zero() {
                return Some(place.broke(
                    BreakKind::PreviousMismatch,
                    Some(seq),
                    "the first entry of a chain must link to nothing",
                ));
            }
            if seq > 0 && self.options.require_genesis {
                return Some(place.broke(
                    BreakKind::GenesisMissing,
                    Some(seq),
                    format!("the log starts at sequence {seq}, not at 0"),
                ));
            }
            return None;
        };
        if seq > expected {
            return Some(place.broke(
                BreakKind::SequenceGap,
                Some(expected),
                format!("sequence {expected} is followed by {seq}"),
            ));
        }
        if seq < expected {
            return Some(place.broke(
                BreakKind::SequenceRegress,
                Some(expected),
                format!("sequence {expected} is followed by {seq}"),
            ));
        }
        if self.previous.as_ref() != Some(prev) {
            return Some(place.broke(
                BreakKind::PreviousMismatch,
                Some(seq),
                "the entry links to a different predecessor",
            ));
        }
        None
    }

    fn start(&self, seq: u64) -> Start {
        match self.plan {
            KeyPlan::Root(root) => {
                if seq > self.options.max_advance {
                    return Start::TooFar;
                }
                match root.advance(seq) {
                    Ok(key) => Start::Key(key),
                    Err(_) => Start::TooFar,
                }
            }
            KeyPlan::From { seq: from, key } if seq == from => Start::Key(key.clone()),
            KeyPlan::From { .. } => Start::Skip,
        }
    }

    fn check_tag(&mut self, place: Place, decoded: &Decoded<'_>) -> Option<Break> {
        let seq = decoded.header.seq;
        if self.key.is_none() {
            match self.start(seq) {
                Start::Key(key) => {
                    self.key = Some(key);
                    self.first_checked.get_or_insert(seq);
                }
                Start::Skip => return None,
                Start::TooFar => {
                    return Some(place.broke(
                        BreakKind::AdvanceTooLong,
                        Some(seq),
                        format!(
                            "the first entry is {seq} steps from the key, the limit is {}",
                            self.options.max_advance
                        ),
                    ));
                }
            }
        }
        let key = self.key.take()?;
        let accepted = key.accepts(&decoded.header.chain, decoded.entry.as_bytes(), &decoded.mac);
        if !matches!(accepted, Ok(true)) {
            return Some(place.broke(
                BreakKind::TagMismatch,
                Some(seq),
                "the keyed tag does not match the entry",
            ));
        }
        match key.evolve() {
            Ok(next) => {
                self.key = Some(next);
                None
            }
            Err(_) => {
                Some(place.broke(BreakKind::TagMismatch, Some(seq), "the key cannot be advanced"))
            }
        }
    }

    fn captured_tag(&self, seq: u64) -> Option<Tag> {
        self.captured.iter().find(|(captured, _)| *captured == seq).map(|(_, tag)| *tag)
    }

    fn check_tail(
        &mut self,
        head_file: Option<Result<Option<Head>, AuditError>>,
    ) -> Result<Option<Break>, AuditError> {
        let (Some((first, _)), Some((last, _))) = (self.first, self.last) else {
            return Ok(None);
        };
        if let Some(anchor) = self.options.expect_head.clone()
            && let Some(found) = self.check_anchor(&anchor, first, last)
        {
            return Ok(Some(found));
        }
        let Some(head_file) = head_file else {
            return Ok(None);
        };
        let head = match head_file {
            Ok(head) => head,
            Err(AuditError::Damaged { reason, .. }) => {
                return Ok(Some(plain(BreakKind::HeadMismatch, None, reason)));
            }
            Err(error) => return Err(error),
        };
        let Some(head) = head else {
            self.warnings.push(Warning::NoHead);
            return Ok(None);
        };
        Ok(self.check_head(&head, first, last))
    }

    fn check_anchor(&self, anchor: &HeadPoint, first: u64, last: u64) -> Option<Break> {
        if anchor.seq < first {
            return Some(plain(
                BreakKind::AnchorMismatch,
                Some(anchor.seq),
                "the supplied head is older than the retained entries and cannot be checked",
            ));
        }
        if anchor.seq > last {
            return Some(plain(
                BreakKind::AnchorMismatch,
                Some(anchor.seq),
                format!("the supplied head is sequence {} but the log ends at {last}", anchor.seq),
            ));
        }
        if self.captured_tag(anchor.seq) != Some(anchor.tag) {
            return Some(plain(
                BreakKind::AnchorMismatch,
                Some(anchor.seq),
                "the entry at the supplied sequence has a different tag",
            ));
        }
        None
    }

    fn check_head(&mut self, head: &Head, first: u64, last: u64) -> Option<Break> {
        if self.chain.as_deref() != Some(head.chain.as_str()) {
            return Some(plain(
                BreakKind::HeadMismatch,
                Some(head.seq),
                "the head file names another chain",
            ));
        }
        if head.seq > last {
            return Some(plain(
                BreakKind::HeadMismatch,
                Some(head.seq),
                format!("the head file records sequence {} but the log ends at {last}", head.seq),
            ));
        }
        if head.seq < first {
            self.warnings.push(Warning::HeadPruned { head_seq: head.seq, first_seq: first });
            return None;
        }
        if self.captured_tag(head.seq) != Some(head.tag) {
            return Some(plain(
                BreakKind::HeadMismatch,
                Some(head.seq),
                "the entry at the head sequence has a different tag",
            ));
        }
        if head.seq < last {
            self.warnings.push(Warning::HeadBehind { head_seq: head.seq, last_seq: last });
        }
        None
    }
}
