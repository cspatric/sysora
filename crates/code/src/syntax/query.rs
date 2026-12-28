use std::cell::Cell;
use std::ops::ControlFlow;
use std::time::Instant;

use serde::Serialize;
use tree_sitter::{Query, QueryCursor, QueryCursorOptions, QueryCursorState, StreamingIterator};

use super::parse::parse;
use super::{SyntaxError, SyntaxLimits};
use crate::language::Language;
use crate::text::clip;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CaptureInfo {
    pub name: String,
    pub node_kind: String,
    pub start_line: usize,
    pub end_line: usize,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct QueryMatchInfo {
    pub pattern: usize,
    pub captures: Vec<CaptureInfo>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryStop {
    Matches,
    Time,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct QueryOutcome {
    pub language: Language,
    pub matches: Vec<QueryMatchInfo>,
    pub stopped: Option<QueryStop>,
    pub match_limit_exceeded: bool,
    pub has_syntax_errors: bool,
}

pub(super) fn run_query_with(
    language: Language,
    tsx: bool,
    source: &[u8],
    query_text: &str,
    limits: &SyntaxLimits,
) -> Result<QueryOutcome, SyntaxError> {
    if query_text.len() > limits.max_query_bytes {
        return Err(SyntaxError::QueryTooLarge {
            size: query_text.len(),
            limit: limits.max_query_bytes,
        });
    }
    let parsed = parse(language, tsx, source, limits)?;
    let query = Query::new(&parsed.grammar, query_text)
        .map_err(|error| SyntaxError::InvalidQuery(error.to_string()))?;
    let names = query.capture_names();
    let deadline = Instant::now() + limits.query_timeout;
    let expired = Cell::new(false);
    let mut progress = |_: &QueryCursorState| {
        if Instant::now() >= deadline {
            expired.set(true);
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let mut cursor = QueryCursor::new();
    cursor.set_match_limit(limits.max_in_flight_matches);
    let mut found = Vec::new();
    let mut stopped = None;
    let mut matches = cursor.matches_with_options(
        &query,
        parsed.tree.root_node(),
        source,
        QueryCursorOptions::new().progress_callback(&mut progress),
    );
    while let Some(matched) = matches.next() {
        if found.len() >= limits.max_query_matches {
            stopped = Some(QueryStop::Matches);
            break;
        }
        let captures = matched
            .captures
            .iter()
            .map(|capture| {
                let node = capture.node;
                let bytes = source.get(node.start_byte()..node.end_byte()).unwrap_or_default();
                CaptureInfo {
                    name: names[capture.index as usize].to_owned(),
                    node_kind: node.kind().to_owned(),
                    start_line: node.start_position().row + 1,
                    end_line: node.end_position().row + 1,
                    text: clip(&String::from_utf8_lossy(bytes), limits.capture_text_bytes),
                }
            })
            .collect();
        found.push(QueryMatchInfo { pattern: matched.pattern_index, captures });
    }
    if expired.get() {
        stopped = Some(QueryStop::Time);
    }
    let match_limit_exceeded = cursor.did_exceed_match_limit();
    Ok(QueryOutcome {
        language,
        matches: found,
        stopped,
        match_limit_exceeded,
        has_syntax_errors: parsed.tree.root_node().has_error(),
    })
}
