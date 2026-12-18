use std::time::{Duration, Instant};

use regex::bytes::{Regex, RegexBuilder};
use serde::Serialize;
use thiserror::Error;

use crate::git::{GitError, ObjectId, Repository};
use crate::path::RelativePath;
use crate::root::{EntryKind, RootError, WalkLimits, WorkspaceRoot};

const BINARY_PROBE_BYTES: usize = 8000;
const MAX_PATTERN_BYTES: usize = 4096;
const MAX_CONTEXT_LINES: usize = 5;
const TIME_CHECK_INTERVAL: usize = 256;

#[derive(Debug, Error)]
pub enum SearchError {
    #[error("the pattern is empty")]
    EmptyPattern,
    #[error("the pattern is longer than {MAX_PATTERN_BYTES} bytes")]
    PatternTooLong,
    #[error("the pattern is not valid: {0}")]
    BadPattern(String),
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    Root(#[from] RootError),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchOptions {
    pub literal: bool,
    pub case_insensitive: bool,
    pub max_matches: usize,
    pub max_files: usize,
    pub max_file_bytes: u64,
    pub max_total_bytes: u64,
    pub max_line_bytes: usize,
    pub context_lines: usize,
    pub path_prefix: Option<RelativePath>,
    pub extensions: Vec<String>,
    pub time_budget: Option<Duration>,
    pub regex_size_limit: usize,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            literal: false,
            case_insensitive: false,
            max_matches: 200,
            max_files: 50_000,
            max_file_bytes: 1024 * 1024,
            max_total_bytes: 256 * 1024 * 1024,
            max_line_bytes: 500,
            context_lines: 0,
            path_prefix: None,
            extensions: Vec::new(),
            time_budget: Some(Duration::from_secs(10)),
            regex_size_limit: 1024 * 1024,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchTruncation {
    Matches,
    Files,
    Bytes,
    Time,
    Listing,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SearchMatch {
    pub path: RelativePath,
    pub line: usize,
    pub column: usize,
    pub text: String,
    pub before: Vec<String>,
    pub after: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct SearchOutcome {
    pub matches: Vec<SearchMatch>,
    pub files_scanned: usize,
    pub skipped_binary: usize,
    pub skipped_large: usize,
    pub skipped_unreadable: usize,
    pub bytes_scanned: u64,
    pub truncated: Option<SearchTruncation>,
}

fn compile(query: &str, options: &SearchOptions) -> Result<Regex, SearchError> {
    if query.is_empty() {
        return Err(SearchError::EmptyPattern);
    }
    if query.len() > MAX_PATTERN_BYTES {
        return Err(SearchError::PatternTooLong);
    }
    let pattern = if options.literal { regex::escape(query) } else { query.to_owned() };
    RegexBuilder::new(&pattern)
        .case_insensitive(options.case_insensitive)
        .size_limit(options.regex_size_limit)
        .dfa_size_limit(options.regex_size_limit.saturating_mul(4))
        .nest_limit(64)
        .build()
        .map_err(|error| {
            SearchError::BadPattern(error.to_string().lines().last().unwrap_or("").to_owned())
        })
}

fn bounded_text(line: &[u8], limit: usize) -> String {
    let mut end = line.len().min(limit);
    while end > 0 && end < line.len() && (line[end] & 0xC0) == 0x80 {
        end -= 1;
    }
    let mut text = String::from_utf8_lossy(&line[..end]).trim_end_matches('\r').to_owned();
    if end < line.len() {
        text.push('…');
    }
    text
}

struct Scanner<'a> {
    regex: Regex,
    options: &'a SearchOptions,
    outcome: SearchOutcome,
    deadline: Option<Instant>,
    counter: usize,
}

impl<'a> Scanner<'a> {
    fn new(query: &str, options: &'a SearchOptions) -> Result<Self, SearchError> {
        Ok(Self {
            regex: compile(query, options)?,
            options,
            outcome: SearchOutcome::default(),
            deadline: options.time_budget.map(|budget| Instant::now() + budget),
            counter: 0,
        })
    }

    fn wanted(&self, path: &RelativePath) -> bool {
        if let Some(prefix) = &self.options.path_prefix
            && !path.starts_with(prefix)
        {
            return false;
        }
        if self.options.extensions.is_empty() {
            return true;
        }
        let name = path.file_name();
        name.rsplit_once('.').is_some_and(|(_, extension)| {
            self.options.extensions.iter().any(|wanted| wanted.eq_ignore_ascii_case(extension))
        })
    }

    fn exhausted(&mut self) -> bool {
        if self.outcome.truncated.is_some() {
            return true;
        }
        self.counter += 1;
        if self.counter.is_multiple_of(TIME_CHECK_INTERVAL)
            && self.deadline.is_some_and(|deadline| Instant::now() > deadline)
        {
            self.outcome.truncated = Some(SearchTruncation::Time);
            return true;
        }
        if self.outcome.files_scanned >= self.options.max_files {
            self.outcome.truncated = Some(SearchTruncation::Files);
            return true;
        }
        if self.outcome.bytes_scanned >= self.options.max_total_bytes {
            self.outcome.truncated = Some(SearchTruncation::Bytes);
            return true;
        }
        false
    }

    fn scan(&mut self, path: &RelativePath, data: &[u8]) {
        self.outcome.files_scanned += 1;
        self.outcome.bytes_scanned += data.len() as u64;
        if data[..data.len().min(BINARY_PROBE_BYTES)].contains(&0) {
            self.outcome.skipped_binary += 1;
            return;
        }
        let context = self.options.context_lines.min(MAX_CONTEXT_LINES);
        let lines: Vec<&[u8]> = data.split(|byte| *byte == b'\n').collect();
        for (index, line) in lines.iter().enumerate() {
            if index % TIME_CHECK_INTERVAL == 0
                && index > 0
                && self.deadline.is_some_and(|deadline| Instant::now() > deadline)
            {
                self.outcome.truncated = Some(SearchTruncation::Time);
                return;
            }
            let Some(found) = self.regex.find(line) else {
                continue;
            };
            if self.outcome.matches.len() >= self.options.max_matches {
                self.outcome.truncated = Some(SearchTruncation::Matches);
                return;
            }
            let limit = self.options.max_line_bytes;
            let before = lines[index.saturating_sub(context)..index]
                .iter()
                .map(|text| bounded_text(text, limit))
                .collect();
            let after = lines[(index + 1).min(lines.len())..(index + 1 + context).min(lines.len())]
                .iter()
                .map(|text| bounded_text(text, limit))
                .collect();
            self.outcome.matches.push(SearchMatch {
                path: path.clone(),
                line: index + 1,
                column: found.start() + 1,
                text: bounded_text(line, limit),
                before,
                after,
            });
        }
    }
}

pub fn search_worktree(
    root: &WorkspaceRoot,
    query: &str,
    options: &SearchOptions,
) -> Result<SearchOutcome, SearchError> {
    let mut scanner = Scanner::new(query, options)?;
    let walk = root.walk_skipping(
        options.path_prefix.as_ref(),
        WalkLimits { max_entries: options.max_files.saturating_mul(2).max(1000), max_depth: 64 },
        &|name| name == ".git",
    )?;
    if walk.truncated {
        scanner.outcome.truncated = Some(SearchTruncation::Listing);
    }
    for entry in walk.entries {
        if entry.metadata.kind != EntryKind::File || !scanner.wanted(&entry.path) {
            continue;
        }
        if scanner.exhausted() {
            break;
        }
        if entry.metadata.size > options.max_file_bytes {
            scanner.outcome.skipped_large += 1;
            continue;
        }
        match root.read_file(&entry.path, options.max_file_bytes) {
            Ok(data) => scanner.scan(&entry.path, &data),
            Err(RootError::TooLarge { .. }) => scanner.outcome.skipped_large += 1,
            Err(_) => scanner.outcome.skipped_unreadable += 1,
        }
    }
    Ok(scanner.outcome)
}

impl Repository {
    pub fn search_tree(
        &self,
        tree: &ObjectId,
        query: &str,
        options: &SearchOptions,
    ) -> Result<SearchOutcome, SearchError> {
        let mut scanner = Scanner::new(query, options)?;
        let listing = self.list_tree(
            tree,
            options.path_prefix.as_ref(),
            options.max_files.saturating_mul(2).max(1000),
        )?;
        if listing.truncated {
            scanner.outcome.truncated = Some(SearchTruncation::Listing);
        }
        for file in listing.files {
            if !matches!(file.entry_type(), crate::git::EntryType::File { .. })
                || !scanner.wanted(&file.path)
            {
                continue;
            }
            if scanner.exhausted() {
                break;
            }
            match self.blob(&file.id, options.max_file_bytes) {
                Ok(object) => scanner.scan(&file.path, &object.data),
                Err(GitError::ObjectTooLarge { .. }) => scanner.outcome.skipped_large += 1,
                Err(GitError::MissingObject { .. }) => scanner.outcome.skipped_unreadable += 1,
                Err(error) => return Err(error.into()),
            }
        }
        Ok(scanner.outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::{SearchError, SearchOptions, SearchTruncation, search_worktree};
    use crate::path::RelativePath;
    use crate::root::WorkspaceRoot;

    fn tree() -> (tempfile::TempDir, WorkspaceRoot) {
        let directory = tempfile::tempdir().unwrap();
        let root = WorkspaceRoot::open(directory.path()).unwrap();
        for (path, content) in [
            ("a.rs", "fn alpha() {}\nfn beta() {}\n// TODO: later\n"),
            ("src/b.rs", "pub fn gamma() {}\nlet todo = 1;\n"),
            ("notes.md", "Todo list\n- alpha\n"),
            ("bin.dat", "xx\0yy alpha\n"),
        ] {
            let path = RelativePath::parse(path).unwrap();
            root.write_file(&path, content.as_bytes(), false, crate::root::WriteMode::CreateNew)
                .unwrap();
        }
        std::fs::create_dir_all(directory.path().join(".git")).unwrap();
        std::fs::write(directory.path().join(".git/config"), "alpha\n").unwrap();
        std::os::unix::fs::symlink("a.rs", directory.path().join("link.rs")).unwrap();
        (directory, root)
    }

    #[test]
    fn matches_are_found_in_text_files_only_and_never_inside_git_or_through_links() {
        let (_directory, root) = tree();
        let outcome = search_worktree(&root, "alpha", &SearchOptions::default()).unwrap();
        let paths: Vec<_> = outcome.matches.iter().map(|found| found.path.to_string()).collect();
        assert_eq!(paths, ["a.rs", "notes.md"]);
        assert_eq!(outcome.skipped_binary, 1);
        assert_eq!(outcome.matches[0].line, 1);
        assert_eq!(outcome.matches[0].column, 4);
        assert_eq!(outcome.truncated, None);
    }

    #[test]
    fn options_shape_the_query() {
        let (_directory, root) = tree();
        let insensitive = SearchOptions { case_insensitive: true, ..SearchOptions::default() };
        let outcome = search_worktree(&root, "todo", &insensitive).unwrap();
        assert_eq!(outcome.matches.len(), 3);
        let literal = SearchOptions { literal: true, ..SearchOptions::default() };
        assert_eq!(search_worktree(&root, "fn (", &literal).unwrap().matches.len(), 0);
        assert!(matches!(
            search_worktree(&root, "fn (", &SearchOptions::default()),
            Err(SearchError::BadPattern(_))
        ));
        let scoped = SearchOptions {
            path_prefix: Some(RelativePath::parse("src").unwrap()),
            ..SearchOptions::default()
        };
        assert_eq!(search_worktree(&root, "fn", &scoped).unwrap().matches.len(), 1);
        let by_extension =
            SearchOptions { extensions: vec!["MD".to_owned()], ..SearchOptions::default() };
        assert_eq!(search_worktree(&root, "alpha", &by_extension).unwrap().matches.len(), 1);
        let context = SearchOptions { context_lines: 1, ..SearchOptions::default() };
        let outcome = search_worktree(&root, "beta", &context).unwrap();
        assert_eq!(outcome.matches[0].before, ["fn alpha() {}"]);
        assert_eq!(outcome.matches[0].after, ["// TODO: later"]);
    }

    #[test]
    fn every_bound_truncates_and_says_so() {
        let (_directory, root) = tree();
        let few = SearchOptions { max_matches: 1, ..SearchOptions::default() };
        let outcome = search_worktree(&root, "fn", &few).unwrap();
        assert_eq!(outcome.matches.len(), 1);
        assert_eq!(outcome.truncated, Some(SearchTruncation::Matches));
        let files = SearchOptions { max_files: 1, ..SearchOptions::default() };
        let outcome = search_worktree(&root, "fn", &files).unwrap();
        assert_eq!(outcome.truncated, Some(SearchTruncation::Files));
        let bytes = SearchOptions { max_total_bytes: 10, ..SearchOptions::default() };
        let outcome = search_worktree(&root, "fn", &bytes).unwrap();
        assert_eq!(outcome.truncated, Some(SearchTruncation::Bytes));
        let large = SearchOptions { max_file_bytes: 5, ..SearchOptions::default() };
        let outcome = search_worktree(&root, "fn", &large).unwrap();
        assert_eq!(outcome.matches.len(), 0);
        assert_eq!(outcome.skipped_large, 4);
        let line = SearchOptions { max_line_bytes: 4, ..SearchOptions::default() };
        let outcome = search_worktree(&root, "alpha", &line).unwrap();
        assert_eq!(outcome.matches[0].text, "fn a…");
    }

    #[test]
    fn hostile_patterns_are_rejected_or_run_in_linear_time() {
        let (_directory, root) = tree();
        let options = SearchOptions::default();
        assert!(matches!(search_worktree(&root, "", &options), Err(SearchError::EmptyPattern)));
        let long = "a".repeat(5000);
        assert!(matches!(
            search_worktree(&root, &long, &options),
            Err(SearchError::PatternTooLong)
        ));
        let nested = format!("{}a{}", "(".repeat(500), ")".repeat(500));
        assert!(search_worktree(&root, &nested, &options).is_err());
        let huge = "a{1000}{1000}{1000}";
        assert!(search_worktree(&root, huge, &options).is_err());
        let started = std::time::Instant::now();
        let backtracking = "(a+)+$";
        let _ = search_worktree(&root, backtracking, &options).unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }
}
