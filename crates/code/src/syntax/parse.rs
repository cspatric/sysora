use std::ops::ControlFlow;
use std::time::Instant;

use tree_sitter::{Language as Grammar, ParseOptions, Parser, Tree};

use super::grammar;
use super::{SyntaxError, SyntaxLimits};
use crate::language::Language;

pub(super) struct Parsed {
    pub tree: Tree,
    pub grammar: Grammar,
}

pub(super) fn parse(
    language: Language,
    tsx: bool,
    source: &[u8],
    limits: &SyntaxLimits,
) -> Result<Parsed, SyntaxError> {
    if !grammar::is_supported(language) {
        return Err(SyntaxError::Unsupported(language));
    }
    let Some(grammar) = grammar::grammar(language, tsx) else {
        return Err(SyntaxError::NotCompiled(language));
    };
    if source.len() > limits.max_source_bytes {
        return Err(SyntaxError::SourceTooLarge {
            size: source.len(),
            limit: limits.max_source_bytes,
        });
    }
    let mut parser = Parser::new();
    parser.set_language(&grammar).map_err(|_| SyntaxError::NotCompiled(language))?;
    let deadline = Instant::now() + limits.parse_timeout;
    let mut progress = |_: &tree_sitter::ParseState| {
        if Instant::now() >= deadline { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
    };
    let mut reader =
        |offset: usize, _: tree_sitter::Point| source.get(offset..).unwrap_or_default();
    let options = ParseOptions::new().progress_callback(&mut progress);
    match parser.parse_with_options(&mut reader, None, Some(options)) {
        Some(tree) => Ok(Parsed { tree, grammar }),
        None if Instant::now() >= deadline => Err(SyntaxError::ParseTimedOut(limits.parse_timeout)),
        None => Err(SyntaxError::ParseFailed),
    }
}
