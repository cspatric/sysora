use std::collections::BTreeMap;

use serde::Serialize;
use tree_sitter::{Query, QueryCursor, StreamingIterator};

use super::parse::parse;
use super::{SyntaxError, SyntaxLimits, grammar};
use crate::language::Language;
use crate::text::clip;

const NAME_BYTES: usize = 256;
const SIGNATURE_BYTES: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SymbolKind {
    Function,
    Method,
    Class,
    Struct,
    Enum,
    Interface,
    Trait,
    Impl,
    Module,
    Type,
    Constant,
    Variable,
    Macro,
}

impl SymbolKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Method => "method",
            Self::Class => "class",
            Self::Struct => "struct",
            Self::Enum => "enum",
            Self::Interface => "interface",
            Self::Trait => "trait",
            Self::Impl => "impl",
            Self::Module => "module",
            Self::Type => "type",
            Self::Constant => "constant",
            Self::Variable => "variable",
            Self::Macro => "macro",
        }
    }

    fn from_capture(name: &str) -> Option<Self> {
        let kind = match name.strip_prefix("definition.")? {
            "function" => Self::Function,
            "method" => Self::Method,
            "class" => Self::Class,
            "struct" => Self::Struct,
            "enum" => Self::Enum,
            "interface" => Self::Interface,
            "trait" => Self::Trait,
            "impl" => Self::Impl,
            "module" => Self::Module,
            "type" => Self::Type,
            "constant" => Self::Constant,
            "variable" => Self::Variable,
            "macro" => Self::Macro,
            _ => return None,
        };
        Some(kind)
    }

    fn holds_methods(self) -> bool {
        matches!(
            self,
            Self::Class | Self::Struct | Self::Enum | Self::Interface | Self::Trait | Self::Impl
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    pub start_line: usize,
    pub end_line: usize,
    pub start_byte: usize,
    pub end_byte: usize,
    pub parent: Option<usize>,
    pub depth: usize,
    pub signature: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Outline {
    pub language: Language,
    pub symbols: Vec<Symbol>,
    pub has_syntax_errors: bool,
    pub truncated: bool,
}

struct Candidate {
    pattern: usize,
    symbol: Symbol,
}

fn line_text(source: &[u8], start: usize) -> String {
    let rest = source.get(start..).unwrap_or_default();
    let end = rest.iter().position(|byte| *byte == b'\n').unwrap_or(rest.len());
    let text = String::from_utf8_lossy(&rest[..end]);
    clip(text.trim(), SIGNATURE_BYTES)
}

fn link_parents(symbols: &mut [Symbol]) {
    let mut stack: Vec<usize> = Vec::new();
    for index in 0..symbols.len() {
        while let Some(top) = stack.last() {
            if symbols[*top].end_byte >= symbols[index].end_byte {
                break;
            }
            stack.pop();
        }
        symbols[index].parent = stack.last().copied();
        symbols[index].depth = stack.len();
        if let Some(parent) = symbols[index].parent
            && symbols[index].kind == SymbolKind::Function
            && symbols[parent].kind.holds_methods()
        {
            symbols[index].kind = SymbolKind::Method;
        }
        stack.push(index);
    }
}

impl Outline {
    pub fn children(&self, index: usize) -> impl Iterator<Item = (usize, &Symbol)> {
        self.symbols.iter().enumerate().filter(move |(_, symbol)| symbol.parent == Some(index))
    }
}

pub(super) fn outline_with(
    language: Language,
    tsx: bool,
    source: &[u8],
    limits: &SyntaxLimits,
) -> Result<Outline, SyntaxError> {
    let parsed = parse(language, tsx, source, limits)?;
    let query = Query::new(&parsed.grammar, grammar::symbol_query(language))
        .map_err(|error| SyntaxError::BuiltInQuery { language, message: error.to_string() })?;
    let names = query.capture_names();
    let name_index = names.iter().position(|name| *name == "name");
    let mut cursor = QueryCursor::new();
    cursor.set_match_limit(limits.max_in_flight_matches);
    let mut found: BTreeMap<(usize, usize), Candidate> = BTreeMap::new();
    let mut matches = cursor.matches(&query, parsed.tree.root_node(), source);
    let mut truncated = false;
    while let Some(matched) = matches.next() {
        let name_node = matched
            .captures
            .iter()
            .find(|capture| Some(capture.index as usize) == name_index)
            .map(|capture| capture.node);
        let definition = matched.captures.iter().find_map(|capture| {
            let kind = SymbolKind::from_capture(names[capture.index as usize])?;
            Some((kind, capture.node))
        });
        let (Some(name_node), Some((kind, node))) = (name_node, definition) else {
            continue;
        };
        let range = (node.start_byte(), node.end_byte());
        let name_bytes =
            source.get(name_node.start_byte()..name_node.end_byte()).unwrap_or_default();
        let candidate = Candidate {
            pattern: matched.pattern_index,
            symbol: Symbol {
                name: clip(&String::from_utf8_lossy(name_bytes), NAME_BYTES),
                kind,
                start_line: node.start_position().row + 1,
                end_line: node.end_position().row + 1,
                start_byte: range.0,
                end_byte: range.1,
                parent: None,
                depth: 0,
                signature: line_text(source, node.start_byte()),
            },
        };
        let keep = found.get(&range).is_none_or(|existing| candidate.pattern < existing.pattern);
        if keep {
            found.insert(range, candidate);
        }
        if found.len() > limits.max_symbols {
            truncated = true;
            break;
        }
    }
    truncated |= cursor.did_exceed_match_limit();
    let mut symbols: Vec<Symbol> = found.into_values().map(|candidate| candidate.symbol).collect();
    symbols.sort_by(|left, right| {
        left.start_byte.cmp(&right.start_byte).then_with(|| right.end_byte.cmp(&left.end_byte))
    });
    symbols.truncate(limits.max_symbols);
    link_parents(&mut symbols);
    Ok(Outline {
        language,
        symbols,
        has_syntax_errors: parsed.tree.root_node().has_error(),
        truncated,
    })
}
