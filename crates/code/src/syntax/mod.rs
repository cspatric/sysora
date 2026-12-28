mod grammar;
mod outline;
mod parse;
mod queries;
mod query;
mod search;
#[cfg(test)]
mod tests;

use std::time::Duration;

use serde::Serialize;
use thiserror::Error;

use crate::language::Language;
use crate::path::RelativePath;

pub use outline::{Outline, Symbol, SymbolKind};
pub use query::{CaptureInfo, QueryMatchInfo, QueryOutcome, QueryStop};
pub use search::{FileSymbol, SymbolSearchOptions, SymbolSearchOutcome, symbols_in_worktree};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxLimits {
    pub max_source_bytes: usize,
    pub parse_timeout: Duration,
    pub max_symbols: usize,
    pub max_query_bytes: usize,
    pub max_query_matches: usize,
    pub max_in_flight_matches: u32,
    pub query_timeout: Duration,
    pub capture_text_bytes: usize,
}

impl Default for SyntaxLimits {
    fn default() -> Self {
        Self {
            max_source_bytes: 1024 * 1024,
            parse_timeout: Duration::from_secs(2),
            max_symbols: 5_000,
            max_query_bytes: 8 * 1024,
            max_query_matches: 1_000,
            max_in_flight_matches: 4_096,
            query_timeout: Duration::from_secs(2),
            capture_text_bytes: 200,
        }
    }
}

#[derive(Debug, Error)]
pub enum SyntaxError {
    #[error("{} has no grammar in this crate", .0.name())]
    Unsupported(Language),
    #[error("the {} grammar was not compiled into this build", .0.name())]
    NotCompiled(Language),
    #[error("source is {size} bytes, over the limit of {limit}")]
    SourceTooLarge { size: usize, limit: usize },
    #[error("parsing did not finish within {0:?}")]
    ParseTimedOut(Duration),
    #[error("the parser could not produce a tree")]
    ParseFailed,
    #[error("query is {size} bytes, over the limit of {limit}")]
    QueryTooLarge { size: usize, limit: usize },
    #[error("invalid query: {0}")]
    InvalidQuery(String),
    #[error(transparent)]
    Root(#[from] crate::root::RootError),
    #[error(transparent)]
    Git(#[from] crate::git::GitError),
    #[error("{0} has no known source language")]
    UnknownLanguage(RelativePath),
    #[error("the built-in query for {} is invalid: {message}", language.name())]
    BuiltInQuery { language: Language, message: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Support {
    pub language: Language,
    pub compiled: bool,
}

pub fn supported_languages() -> Vec<Support> {
    grammar::SUPPORTED
        .iter()
        .map(|language| Support { language: *language, compiled: grammar::is_compiled(*language) })
        .collect()
}

pub fn is_compiled(language: Language) -> bool {
    grammar::is_compiled(language)
}

pub(crate) fn is_tsx(path: &RelativePath) -> bool {
    path.file_name()
        .rsplit_once('.')
        .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("tsx"))
}

pub fn outline(
    language: Language,
    source: &[u8],
    limits: &SyntaxLimits,
) -> Result<Outline, SyntaxError> {
    outline::outline_with(language, false, source, limits)
}

pub fn outline_path(
    path: &RelativePath,
    source: &[u8],
    limits: &SyntaxLimits,
) -> Result<Outline, SyntaxError> {
    let language =
        Language::from_path(path).ok_or_else(|| SyntaxError::UnknownLanguage(path.clone()))?;
    outline::outline_with(language, is_tsx(path), source, limits)
}

pub fn run_query(
    language: Language,
    source: &[u8],
    query_text: &str,
    limits: &SyntaxLimits,
) -> Result<QueryOutcome, SyntaxError> {
    query::run_query_with(language, false, source, query_text, limits)
}

pub fn run_query_path(
    path: &RelativePath,
    source: &[u8],
    query_text: &str,
    limits: &SyntaxLimits,
) -> Result<QueryOutcome, SyntaxError> {
    let language =
        Language::from_path(path).ok_or_else(|| SyntaxError::UnknownLanguage(path.clone()))?;
    query::run_query_with(language, is_tsx(path), source, query_text, limits)
}
