use std::collections::VecDeque;
use std::path::Path;

use serde::Serialize;

use crate::entry::{EntryView, decode, view_of};
use crate::error::AuditError;
use crate::layout::list_segments;
use crate::lines::Line;
use crate::scan::{Located, SegmentReader};

pub const MAX_SHOWN: usize = 1_000;
pub const DEFAULT_SHOWN: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    pub session: Option<String>,
    pub kind: Option<String>,
    pub from_seq: Option<u64>,
    pub last: usize,
}

impl Default for Filter {
    fn default() -> Self {
        Self { session: None, kind: None, from_seq: None, last: DEFAULT_SHOWN }
    }
}

impl Filter {
    fn accepts(&self, view: &EntryView) -> bool {
        if self.from_seq.is_some_and(|from| view.seq < from) {
            return false;
        }
        if self.kind.as_deref().is_some_and(|kind| view.kind() != kind) {
            return false;
        }
        if let Some(session) = &self.session {
            return view.session() == Some(session.as_str());
        }
        true
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Shown {
    pub entries: Vec<EntryView>,
    pub scanned: u64,
    pub matched: u64,
    pub unreadable: u64,
    pub verified: bool,
}

pub fn read_entries(dir: &Path, filter: &Filter) -> Result<Shown, AuditError> {
    let limit = filter.last.clamp(1, MAX_SHOWN);
    let listing = list_segments(dir)?;
    let mut kept: VecDeque<EntryView> = VecDeque::new();
    let mut scanned = 0_u64;
    let mut matched = 0_u64;
    let mut unreadable = 0_u64;
    for segment in &listing.segments {
        let mut reader = SegmentReader::open(&segment.path)?;
        while let Some(Located { line, .. }) = reader.next_line()? {
            let Line::Complete(bytes) = line else {
                unreadable += 1;
                continue;
            };
            scanned += 1;
            let view = decode(&bytes).ok().and_then(|decoded| view_of(decoded.entry).ok());
            let Some(view) = view else {
                unreadable += 1;
                continue;
            };
            if !filter.accepts(&view) {
                continue;
            }
            matched += 1;
            if kept.len() == limit {
                kept.pop_front();
            }
            kept.push_back(view);
        }
    }
    Ok(Shown { entries: kept.into(), scanned, matched, unreadable, verified: false })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{Filter, MAX_SHOWN, read_entries};
    use crate::event::{Actor, Event};
    use crate::writer::{AuditConfig, Writer};
    use sysora_telemetry::Timestamp;

    fn log_with_sessions(base: &std::path::Path) -> std::path::PathBuf {
        let directory = base.join("audit");
        let (mut writer, _key) = Writer::initialize(
            &directory,
            &AuditConfig::default(),
            Timestamp::from_unix_millis(1),
            &Actor::system("test"),
        )
        .unwrap();
        for index in 0..6_u32 {
            let session = if index % 2 == 0 { "s-even" } else { "s-odd" };
            writer
                .append(
                    Timestamp::from_unix_millis(10 + u64::from(index)),
                    &Actor::agent("agent"),
                    &Event::StateChanged {
                        session: session.to_owned(),
                        from: "a".to_owned(),
                        to: "b".to_owned(),
                        reason: format!("step {index}"),
                    },
                )
                .unwrap();
        }
        directory
    }

    #[test]
    fn entries_are_listed_in_order_and_the_last_n_are_kept() {
        let base = tempfile::tempdir().unwrap();
        let directory = log_with_sessions(base.path());
        let all = read_entries(&directory, &Filter { last: 100, ..Filter::default() }).unwrap();
        let seqs: Vec<u64> = all.entries.iter().map(|view| view.seq).collect();
        assert_eq!(seqs, [0, 1, 2, 3, 4, 5, 6]);
        assert_eq!(all.matched, 7);
        assert!(!all.verified);
        let tail = read_entries(&directory, &Filter { last: 2, ..Filter::default() }).unwrap();
        let seqs: Vec<u64> = tail.entries.iter().map(|view| view.seq).collect();
        assert_eq!(seqs, [5, 6]);
        assert_eq!(tail.matched, 7);
    }

    #[test]
    fn filters_select_by_session_kind_and_sequence() {
        let base = tempfile::tempdir().unwrap();
        let directory = log_with_sessions(base.path());
        let session = Filter { session: Some("s-odd".to_owned()), last: 100, ..Filter::default() };
        assert_eq!(read_entries(&directory, &session).unwrap().matched, 3);
        let kind =
            Filter { kind: Some("chain_started".to_owned()), last: 100, ..Filter::default() };
        assert_eq!(read_entries(&directory, &kind).unwrap().matched, 1);
        let from = Filter { from_seq: Some(4), last: 100, ..Filter::default() };
        assert_eq!(read_entries(&directory, &from).unwrap().matched, 3);
    }

    #[test]
    fn the_limit_is_clamped_to_the_maximum() {
        let base = tempfile::tempdir().unwrap();
        let directory = log_with_sessions(base.path());
        let shown = read_entries(&directory, &Filter { last: MAX_SHOWN * 10, ..Filter::default() })
            .unwrap();
        assert_eq!(shown.entries.len(), 7);
    }

    #[test]
    fn unreadable_lines_are_counted_not_fatal() {
        let base = tempfile::tempdir().unwrap();
        let directory = log_with_sessions(base.path());
        let path = directory.join("segment-000001.jsonl");
        let mut text = fs::read_to_string(&path).unwrap();
        text.push_str("not json\n");
        fs::write(&path, text).unwrap();
        let shown = read_entries(&directory, &Filter { last: 100, ..Filter::default() }).unwrap();
        assert_eq!(shown.unreadable, 1);
        assert_eq!(shown.matched, 7);
    }
}
