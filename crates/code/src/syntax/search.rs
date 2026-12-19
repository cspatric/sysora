use std::time::{Duration, Instant};

use serde::Serialize;

use super::outline::{Symbol, SymbolKind, outline_with};
use super::{SyntaxError, SyntaxLimits, grammar, is_tsx};
use crate::git::{EntryType, GitError, ObjectId, Repository};
use crate::language::Language;
use crate::path::RelativePath;
use crate::root::{EntryKind, RootError, WalkLimits, WorkspaceRoot};
use crate::search::SearchTruncation;

#[derive(Clone, Debug)]
pub struct SymbolSearchOptions {
    pub name: Option<String>,
    pub exact: bool,
    pub kinds: Vec<SymbolKind>,
    pub languages: Vec<Language>,
    pub path_prefix: Option<RelativePath>,
    pub max_results: usize,
    pub max_files: usize,
    pub max_total_bytes: u64,
    pub budget: Duration,
    pub limits: SyntaxLimits,
}

impl Default for SymbolSearchOptions {
    fn default() -> Self {
        Self {
            name: None,
            exact: false,
            kinds: Vec::new(),
            languages: Vec::new(),
            path_prefix: None,
            max_results: 200,
            max_files: 5_000,
            max_total_bytes: 64 * 1024 * 1024,
            budget: Duration::from_secs(10),
            limits: SyntaxLimits::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FileSymbol {
    pub path: RelativePath,
    pub symbol: Symbol,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct SymbolSearchOutcome {
    pub symbols: Vec<FileSymbol>,
    pub files_parsed: usize,
    pub files_with_errors: usize,
    pub skipped_large: usize,
    pub skipped_unreadable: usize,
    pub skipped_failed: usize,
    pub skipped_not_compiled: Vec<Language>,
    pub truncated: Option<SearchTruncation>,
}

enum Loaded {
    Data(Vec<u8>),
    TooLarge,
    Unreadable,
}

struct Scanner<'a> {
    options: &'a SymbolSearchOptions,
    needle: Option<String>,
    started: Instant,
    bytes: u64,
    considered: usize,
    outcome: SymbolSearchOutcome,
}

impl<'a> Scanner<'a> {
    fn new(options: &'a SymbolSearchOptions) -> Self {
        Self {
            options,
            needle: options.name.as_ref().map(|name| name.to_lowercase()),
            started: Instant::now(),
            bytes: 0,
            considered: 0,
            outcome: SymbolSearchOutcome::default(),
        }
    }

    fn language_of(&self, path: &RelativePath) -> Option<Language> {
        let language = Language::from_path(path)?;
        if !grammar::is_supported(language) {
            return None;
        }
        if !self.options.languages.is_empty() && !self.options.languages.contains(&language) {
            return None;
        }
        if let Some(prefix) = &self.options.path_prefix
            && !path.starts_with(prefix)
        {
            return None;
        }
        Some(language)
    }

    fn exhausted(&mut self) -> bool {
        if self.outcome.truncated.is_some() {
            return true;
        }
        let reason = if self.outcome.symbols.len() >= self.options.max_results {
            Some(SearchTruncation::Matches)
        } else if self.considered >= self.options.max_files {
            Some(SearchTruncation::Files)
        } else if self.bytes >= self.options.max_total_bytes {
            Some(SearchTruncation::Bytes)
        } else if self.started.elapsed() >= self.options.budget {
            Some(SearchTruncation::Time)
        } else {
            None
        };
        self.outcome.truncated = reason;
        reason.is_some()
    }

    fn accepts(&self, symbol: &Symbol) -> bool {
        if !self.options.kinds.is_empty() && !self.options.kinds.contains(&symbol.kind) {
            return false;
        }
        match &self.needle {
            None => true,
            Some(needle) if self.options.exact => symbol.name.to_lowercase() == *needle,
            Some(needle) => symbol.name.to_lowercase().contains(needle.as_str()),
        }
    }

    fn offer(&mut self, path: &RelativePath, load: impl FnOnce(u64) -> Loaded) {
        let Some(language) = self.language_of(path) else {
            return;
        };
        if self.exhausted() {
            return;
        }
        if !grammar::is_compiled(language) {
            if !self.outcome.skipped_not_compiled.contains(&language) {
                self.outcome.skipped_not_compiled.push(language);
            }
            return;
        }
        self.considered += 1;
        let limit = u64::try_from(self.options.limits.max_source_bytes).unwrap_or(u64::MAX);
        let data = match load(limit) {
            Loaded::Data(data) => data,
            Loaded::TooLarge => {
                self.outcome.skipped_large += 1;
                return;
            }
            Loaded::Unreadable => {
                self.outcome.skipped_unreadable += 1;
                return;
            }
        };
        self.bytes = self.bytes.saturating_add(u64::try_from(data.len()).unwrap_or(u64::MAX));
        match outline_with(language, is_tsx(path), &data, &self.options.limits) {
            Ok(found) => {
                self.outcome.files_parsed += 1;
                self.outcome.files_with_errors += usize::from(found.has_syntax_errors);
                for symbol in found.symbols {
                    if self.accepts(&symbol) {
                        if self.outcome.symbols.len() >= self.options.max_results {
                            self.outcome.truncated = Some(SearchTruncation::Matches);
                            return;
                        }
                        self.outcome.symbols.push(FileSymbol { path: path.clone(), symbol });
                    }
                }
            }
            Err(SyntaxError::SourceTooLarge { .. }) => self.outcome.skipped_large += 1,
            Err(_) => self.outcome.skipped_failed += 1,
        }
    }
}

pub fn symbols_in_worktree(
    root: &WorkspaceRoot,
    options: &SymbolSearchOptions,
) -> Result<SymbolSearchOutcome, SyntaxError> {
    let mut scanner = Scanner::new(options);
    let walk = root.walk_skipping(
        options.path_prefix.as_ref(),
        WalkLimits { max_entries: options.max_files.saturating_mul(4).max(1000), max_depth: 64 },
        &|name| name == ".git" || name == "node_modules",
    )?;
    if walk.truncated {
        scanner.outcome.truncated = Some(SearchTruncation::Listing);
    }
    for entry in walk.entries {
        if entry.metadata.kind != EntryKind::File {
            continue;
        }
        scanner.offer(&entry.path, |limit| match root.read_file(&entry.path, limit) {
            Ok(data) => Loaded::Data(data),
            Err(RootError::TooLarge { .. }) => Loaded::TooLarge,
            Err(_) => Loaded::Unreadable,
        });
    }
    Ok(scanner.outcome)
}

impl Repository {
    pub fn symbols_in_tree(
        &self,
        tree: &ObjectId,
        options: &SymbolSearchOptions,
    ) -> Result<SymbolSearchOutcome, SyntaxError> {
        let mut scanner = Scanner::new(options);
        let listing = self.list_tree(
            tree,
            options.path_prefix.as_ref(),
            options.max_files.saturating_mul(4).max(1000),
        )?;
        if listing.truncated {
            scanner.outcome.truncated = Some(SearchTruncation::Listing);
        }
        let mut failure: Option<GitError> = None;
        for file in listing.files {
            if !matches!(file.entry_type(), EntryType::File { .. }) {
                continue;
            }
            scanner.offer(&file.path, |limit| match self.blob(&file.id, limit) {
                Ok(object) => Loaded::Data(object.data.clone()),
                Err(GitError::ObjectTooLarge { .. }) => Loaded::TooLarge,
                Err(GitError::MissingObject { .. }) => Loaded::Unreadable,
                Err(error) => {
                    failure = Some(error);
                    Loaded::Unreadable
                }
            });
            if failure.is_some() {
                break;
            }
        }
        match failure {
            Some(error) => Err(error.into()),
            None => Ok(scanner.outcome),
        }
    }
}
