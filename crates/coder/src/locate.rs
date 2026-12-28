use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::time::{Duration, Instant};

use serde::Serialize;
use sysora_code::{
    BlameOptions, EntryKind, FileSymbol, LogOptions, ObjectId, RelativePath, Repository,
    SearchOptions, SymbolSearchOptions, SyntaxLimits, WalkLimits, WorkspaceRoot, is_test_path,
    outline_path, search_worktree, symbols_in_worktree,
};

use crate::candidates::{Extracted, extract};
use crate::error::CoderError;
use crate::incident::Incident;
use crate::source::Source;
use crate::util::clip;

const MIN_SCORE: u32 = 50;
const MAX_TIED_FILES: usize = 5;
const MAX_DEFINITION_FILES: usize = 5;
const MAX_MESSAGE_FILES: usize = 6;
const MAX_KEY_FILES: usize = 10;
const MAX_GENERIC_TERMS: usize = 32;
const MAX_UNRESOLVED: usize = 24;
const READ_LIMIT: u64 = 2 * 1024 * 1024;
const SECONDS_PER_DAY: u64 = 86_400;

#[derive(Clone, Debug)]
pub struct LocateOptions {
    pub max_candidates: usize,
    pub max_files: usize,
    pub budget: Duration,
    pub history_files: usize,
    pub history_commits: usize,
    pub recent_window_days: u64,
}

impl Default for LocateOptions {
    fn default() -> Self {
        Self {
            max_candidates: 10,
            max_files: 100_000,
            budget: Duration::from_secs(20),
            history_files: 8,
            history_commits: 8,
            recent_window_days: 14,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SignalKind {
    Path,
    FrameLine,
    Symbol,
    Message,
    Key,
    RecentChange,
}

impl SignalKind {
    fn cap(self) -> u32 {
        match self {
            Self::Path => 260,
            Self::FrameLine | Self::RecentChange => 30,
            Self::Symbol => 130,
            Self::Message => 100,
            Self::Key => 60,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Signal {
    pub kind: SignalKind,
    pub weight: u32,
    pub detail: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Strength {
    Strong,
    Moderate,
    Weak,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CommitNote {
    pub commit: String,
    pub summary: String,
    pub committed_unix: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Candidate {
    pub path: String,
    pub score: u32,
    pub strength: Strength,
    pub line: Option<u32>,
    pub symbol: Option<String>,
    pub signals: Vec<Signal>,
    pub blame: Option<CommitNote>,
    pub recent: Vec<CommitNote>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LocateStatus {
    Found,
    NotFound { reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Location {
    pub status: LocateStatus,
    pub candidates: Vec<Candidate>,
    pub unresolved_paths: Vec<String>,
    pub generic_terms: Vec<String>,
    pub files_seen: usize,
    pub truncated: bool,
}

impl Location {
    pub fn paths(&self) -> Vec<&str> {
        self.candidates.iter().map(|candidate| candidate.path.as_str()).collect()
    }

    pub fn summary(&self) -> String {
        match &self.status {
            LocateStatus::NotFound { reason } => format!("no candidate location: {reason}"),
            LocateStatus::Found => {
                let mut lines = Vec::new();
                for candidate in &self.candidates {
                    let mut line = format!("{} (score {}", candidate.path, candidate.score);
                    if let Some(number) = candidate.line {
                        let _ = write!(line, ", line {number}");
                    }
                    if let Some(symbol) = &candidate.symbol {
                        let _ = write!(line, ", in {symbol}");
                    }
                    line.push(')');
                    lines.push(line);
                }
                lines.join("\n")
            }
        }
    }
}

#[derive(Default)]
struct Entry {
    signals: Vec<Signal>,
    line: Option<u32>,
    function: Option<String>,
}

fn score_of(signals: &[Signal]) -> u32 {
    let mut per_kind: BTreeMap<SignalKind, u32> = BTreeMap::new();
    for signal in signals {
        let total = per_kind.entry(signal.kind).or_default();
        *total = total.saturating_add(signal.weight);
    }
    per_kind.into_iter().map(|(kind, total)| total.min(kind.cap())).sum()
}

fn strength_of(score: u32) -> Strength {
    if score >= 200 {
        Strength::Strong
    } else if score >= 100 {
        Strength::Moderate
    } else {
        Strength::Weak
    }
}

fn shared_suffix(parts: &[&str], path: &RelativePath) -> usize {
    let components: Vec<&str> = path.components().collect();
    parts
        .iter()
        .rev()
        .zip(components.iter().rev())
        .take_while(|(left, right)| left == right)
        .count()
}

fn path_weight(shared: usize, mention_depth: usize, tied: usize) -> u32 {
    let base = if shared == 1 && mention_depth > 1 {
        60
    } else {
        100 + 40 * u32::try_from(shared.saturating_sub(1).min(3)).unwrap_or(0)
    };
    let penalty = 10 * u32::try_from(tied.saturating_sub(1)).unwrap_or(0);
    base.saturating_sub(penalty).max(20)
}

struct Run<'a> {
    root: &'a WorkspaceRoot,
    options: &'a LocateOptions,
    deadline: Instant,
    files: Vec<RelativePath>,
    book: BTreeMap<String, Entry>,
    unresolved: Vec<String>,
    generic: BTreeSet<String>,
    truncated: bool,
}

impl<'a> Run<'a> {
    fn new(root: &'a WorkspaceRoot, options: &'a LocateOptions) -> Self {
        Self {
            root,
            options,
            deadline: Instant::now() + options.budget,
            files: Vec::new(),
            book: BTreeMap::new(),
            unresolved: Vec::new(),
            generic: BTreeSet::new(),
            truncated: false,
        }
    }

    fn remaining(&self) -> Option<Duration> {
        let now = Instant::now();
        (now < self.deadline).then(|| self.deadline - now)
    }

    fn note_generic(&mut self, term: &str) {
        if self.generic.len() < MAX_GENERIC_TERMS {
            self.generic.insert(clip(term, 80));
        }
    }

    fn add(&mut self, path: &RelativePath, signal: Signal) {
        self.book.entry(path.to_string()).or_default().signals.push(signal);
    }

    fn list_files(&mut self) -> Result<(), CoderError> {
        let walk = self.root.walk_skipping(
            None,
            WalkLimits { max_entries: self.options.max_files, max_depth: 64 },
            &|name| name == ".git" || name == "node_modules",
        )?;
        self.truncated |= walk.truncated;
        self.files = walk
            .entries
            .into_iter()
            .filter(|entry| entry.metadata.kind == EntryKind::File)
            .map(|entry| entry.path)
            .collect();
        Ok(())
    }

    fn paths(&mut self, extracted: &Extracted) {
        let mut by_name: BTreeMap<&str, Vec<&RelativePath>> = BTreeMap::new();
        for path in &self.files {
            by_name.entry(path.file_name()).or_default().push(path);
        }
        let mut found: Vec<(RelativePath, Signal, Option<u32>, Option<String>)> = Vec::new();
        let mut unresolved = Vec::new();
        for mention in &extracted.paths {
            let parts: Vec<&str> = mention
                .text
                .split('/')
                .filter(|part| !part.is_empty() && *part != "." && *part != "..")
                .collect();
            let Some(name) = parts.last() else {
                continue;
            };
            let Some(same) = by_name.get(name) else {
                unresolved.push(mention.text.clone());
                continue;
            };
            let scored: Vec<(usize, &RelativePath)> =
                same.iter().map(|path| (shared_suffix(&parts, path), *path)).collect();
            let best = scored.iter().map(|(count, _)| *count).max().unwrap_or(0);
            let winners: Vec<&(usize, &RelativePath)> =
                scored.iter().filter(|(count, _)| *count == best).collect();
            if winners.len() > MAX_TIED_FILES {
                unresolved.push(mention.text.clone());
                continue;
            }
            for (count, path) in winners.iter().map(|pair| **pair) {
                let weight = path_weight(count, parts.len(), winners.len());
                let detail = format!(
                    "the incident names {} and {count} trailing path component(s) match",
                    clip(&mention.text, 120)
                );
                found.push((
                    path.clone(),
                    Signal { kind: SignalKind::Path, weight, detail },
                    mention.line,
                    mention.function.clone(),
                ));
            }
        }
        for (path, signal, line, function) in found {
            let key = path.to_string();
            self.add(&path, signal);
            if let Some(number) = line {
                let entry = self.book.entry(key).or_default();
                entry.line.get_or_insert(number);
                entry.signals.push(Signal {
                    kind: SignalKind::FrameLine,
                    weight: 30,
                    detail: format!("a stack frame points at line {number}"),
                });
            }
            if let Some(name) = function {
                self.book.entry(path.to_string()).or_default().function.get_or_insert(name);
            }
        }
        unresolved.sort();
        unresolved.dedup();
        unresolved.truncate(MAX_UNRESOLVED);
        self.unresolved = unresolved;
    }

    fn symbols(&mut self, extracted: &Extracted) {
        let mut wanted: BTreeMap<String, u32> = BTreeMap::new();
        for name in &extracted.identifiers {
            wanted.insert(name.clone(), 50);
        }
        for mention in &extracted.paths {
            if let Some(function) = &mention.function {
                wanted.insert(function.clone(), 80);
            }
        }
        if wanted.is_empty() {
            return;
        }
        let Some(budget) = self.remaining() else {
            self.truncated = true;
            return;
        };
        let options = SymbolSearchOptions {
            max_results: 200_000,
            max_files: self.options.max_files.min(20_000),
            budget,
            ..SymbolSearchOptions::default()
        };
        let Ok(outcome) = symbols_in_worktree(self.root, &options) else {
            return;
        };
        self.truncated |= outcome.truncated.is_some();
        let mut index: BTreeMap<&str, Vec<&FileSymbol>> = BTreeMap::new();
        for symbol in &outcome.symbols {
            if wanted.contains_key(symbol.symbol.name.as_str()) {
                index.entry(symbol.symbol.name.as_str()).or_default().push(symbol);
            }
        }
        let mut hits: Vec<(RelativePath, Signal)> = Vec::new();
        let mut generic = Vec::new();
        for (name, weight) in &wanted {
            let Some(defined) = index.get(name.as_str()) else {
                continue;
            };
            let files: BTreeSet<&RelativePath> =
                defined.iter().map(|symbol| &symbol.path).collect();
            if files.len() > MAX_DEFINITION_FILES {
                generic.push(name.clone());
                continue;
            }
            for symbol in defined {
                hits.push((
                    symbol.path.clone(),
                    Signal {
                        kind: SignalKind::Symbol,
                        weight: *weight,
                        detail: format!(
                            "defines {name} at line {} and the incident mentions it",
                            symbol.symbol.start_line
                        ),
                    },
                ));
            }
        }
        for name in generic {
            self.note_generic(&name);
        }
        for (path, signal) in hits {
            self.add(&path, signal);
        }
    }

    fn search(&mut self, text: &str) -> Vec<(RelativePath, usize)> {
        let Some(budget) = self.remaining() else {
            self.truncated = true;
            return Vec::new();
        };
        let options = SearchOptions {
            literal: true,
            max_matches: 60,
            max_files: self.options.max_files,
            time_budget: Some(budget.min(Duration::from_secs(5))),
            ..SearchOptions::default()
        };
        let Ok(outcome) = search_worktree(self.root, text, &options) else {
            return Vec::new();
        };
        self.truncated |= outcome.truncated.is_some();
        let mut first: BTreeMap<RelativePath, usize> = BTreeMap::new();
        for found in outcome.matches {
            first.entry(found.path).or_insert(found.line);
        }
        first.into_iter().collect()
    }

    fn literal(&mut self, kind: SignalKind, text: &str, weight: u32, file_limit: usize) -> bool {
        let hits = self.search(text);
        if hits.is_empty() {
            return false;
        }
        if hits.len() > file_limit {
            self.note_generic(text);
            return true;
        }
        for (path, line) in hits {
            let weight = if is_test_path(&path) { weight / 2 } else { weight };
            let label = if kind == SignalKind::Message { "message" } else { "key" };
            self.add(
                &path,
                Signal {
                    kind,
                    weight,
                    detail: format!("contains the {label} {} at line {line}", clip(text, 80)),
                },
            );
        }
        true
    }

    fn literals(&mut self, extracted: &Extracted) {
        for message in &extracted.messages {
            if self.literal(SignalKind::Message, message, 50, MAX_MESSAGE_FILES) {
                continue;
            }
            let words: Vec<&str> = message.split_whitespace().collect();
            if words.len() >= 6 {
                let head = words[..5].join(" ");
                let tail = words[words.len() - 5..].join(" ");
                if !self.literal(SignalKind::Message, &head, 35, MAX_MESSAGE_FILES) {
                    self.literal(SignalKind::Message, &tail, 35, MAX_MESSAGE_FILES);
                }
            }
        }
        for key in &extracted.keys {
            self.literal(SignalKind::Key, key, 30, MAX_KEY_FILES);
        }
    }

    fn ranked(&self) -> Vec<(String, u32)> {
        let mut scored: Vec<(String, u32)> = self
            .book
            .iter()
            .map(|(path, entry)| (path.clone(), score_of(&entry.signals)))
            .filter(|(_, score)| *score >= MIN_SCORE)
            .collect();
        scored.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
        scored
    }
}

struct History<'a> {
    repository: &'a Repository,
    commit: &'a ObjectId,
    reference: i64,
}

impl History<'_> {
    fn note(id: &ObjectId, summary: &str, time: i64) -> CommitNote {
        CommitNote {
            commit: id.short(),
            summary: clip(summary.lines().next().unwrap_or(""), 120),
            committed_unix: time,
        }
    }

    fn blame(&self, path: &RelativePath, line: u32) -> Option<CommitNote> {
        let options = BlameOptions {
            line_range: Some((line as usize, line as usize)),
            time_budget: Some(Duration::from_secs(3)),
            ..BlameOptions::default()
        };
        let outcome = self.repository.blame(self.commit, path, &options).ok()?;
        let id = outcome.lines.first()?.commit?;
        let found = outcome.commits.get(&id)?;
        Some(Self::note(&id, &found.summary, found.author.time))
    }

    fn recent(&self, path: &RelativePath, count: usize) -> Vec<CommitNote> {
        let options = LogOptions {
            max_count: count.max(1),
            path: Some(path.clone()),
            time_budget: Some(Duration::from_secs(3)),
            ..LogOptions::default()
        };
        let Ok(outcome) = self.repository.log(self.commit, &options) else {
            return Vec::new();
        };
        outcome
            .entries
            .iter()
            .map(|entry| Self::note(&entry.id, &entry.summary, entry.committer.time))
            .collect()
    }
}

fn enclosing_symbol(root: &WorkspaceRoot, path: &RelativePath, line: u32) -> Option<String> {
    let bytes = root.read_file(path, READ_LIMIT).ok()?;
    let outline = outline_path(path, &bytes, &SyntaxLimits::default()).ok()?;
    let line = line as usize;
    outline
        .symbols
        .iter()
        .filter(|symbol| symbol.start_line <= line && line <= symbol.end_line)
        .max_by_key(|symbol| symbol.depth)
        .map(|symbol| symbol.name.clone())
}

fn line_count(root: &WorkspaceRoot, path: &RelativePath) -> Option<usize> {
    let bytes = root.read_file(path, READ_LIMIT).ok()?;
    Some(bytes.split(|byte| *byte == b'\n').count())
}

fn reference_time(history: Option<&History<'_>>, incident: &Incident) -> Option<i64> {
    if let Some(onset) = incident.onset_unix_ms {
        return i64::try_from(onset / 1000).ok();
    }
    history.map(|history| history.reference)
}

fn build_candidates(run: &mut Run<'_>, source: &Source, incident: &Incident) -> Vec<Candidate> {
    let ranked = run.ranked();
    let head = source.repository().zip(source.commit()).map(|(repository, commit)| {
        let reference =
            repository.commit(commit).map(|found| found.committer.time).unwrap_or_default();
        History { repository, commit, reference }
    });
    let reference = reference_time(head.as_ref(), incident);
    let window =
        i64::try_from(run.options.recent_window_days * SECONDS_PER_DAY).unwrap_or(i64::MAX);
    let mut recents: BTreeMap<String, Vec<CommitNote>> = BTreeMap::new();
    if let Some(history) = &head {
        for (path, _) in ranked.iter().take(run.options.history_files) {
            let Ok(relative) = RelativePath::parse(path) else {
                continue;
            };
            let notes = history.recent(&relative, run.options.history_commits);
            let close = notes.iter().find(|note| {
                reference.is_some_and(|at| {
                    note.committed_unix <= at && at - note.committed_unix <= window
                })
            });
            if let Some(note) = close {
                let detail = format!(
                    "changed in {} shortly before the reference time: {}",
                    note.commit, note.summary
                );
                run.book.entry(path.clone()).or_default().signals.push(Signal {
                    kind: SignalKind::RecentChange,
                    weight: 30,
                    detail,
                });
            }
            recents.insert(path.clone(), notes);
        }
    }
    let ranked = run.ranked();
    let mut candidates = Vec::new();
    for (path, score) in ranked.into_iter().take(run.options.max_candidates) {
        let entry = run.book.get(&path);
        let mut signals = entry.map(|found| found.signals.clone()).unwrap_or_default();
        signals.sort_by(|left, right| {
            right.weight.cmp(&left.weight).then_with(|| left.detail.cmp(&right.detail))
        });
        let relative = RelativePath::parse(&path).ok();
        let lines = relative.as_ref().and_then(|found| line_count(run.root, found));
        let line = entry
            .and_then(|found| found.line)
            .filter(|number| lines.is_some_and(|total| *number as usize <= total));
        let symbol = match (&relative, line) {
            (Some(found), Some(number)) => enclosing_symbol(run.root, found, number)
                .or_else(|| entry.and_then(|found| found.function.clone())),
            _ => entry.and_then(|found| found.function.clone()),
        };
        let blame = match (&head, &relative, line) {
            (Some(history), Some(found), Some(number)) => history.blame(found, number),
            _ => None,
        };
        candidates.push(Candidate {
            strength: strength_of(score),
            path: path.clone(),
            score,
            line,
            symbol,
            signals,
            blame,
            recent: recents.remove(&path).unwrap_or_default().into_iter().take(3).collect(),
        });
    }
    candidates
}

pub fn locate(
    root: &WorkspaceRoot,
    source: &Source,
    incident: &Incident,
    options: &LocateOptions,
) -> Result<Location, CoderError> {
    let extracted = extract(&incident.text);
    let mut run = Run::new(root, options);
    run.list_files()?;
    let files_seen = run.files.len();
    if extracted.is_empty() {
        return Ok(Location {
            status: LocateStatus::NotFound {
                reason:
                    "the incident carries no path, symbol, message or key that could be looked for"
                        .to_owned(),
            },
            candidates: Vec::new(),
            unresolved_paths: Vec::new(),
            generic_terms: Vec::new(),
            files_seen,
            truncated: extracted.truncated,
        });
    }
    run.paths(&extracted);
    run.symbols(&extracted);
    run.literals(&extracted);
    let candidates = build_candidates(&mut run, source, incident);
    let status = if candidates.is_empty() {
        LocateStatus::NotFound {
            reason:
                "no path, symbol, message or key of the incident matches the repository well enough"
                    .to_owned(),
        }
    } else {
        LocateStatus::Found
    };
    Ok(Location {
        status,
        candidates,
        unresolved_paths: run.unresolved,
        generic_terms: run.generic.into_iter().collect(),
        files_seen,
        truncated: run.truncated || extracted.truncated,
    })
}

#[cfg(test)]
mod tests {
    use sysora_code::{RelativePath, WorkspaceRoot, WriteMode};

    use super::{LocateOptions, LocateStatus, SignalKind, Strength, locate, path_weight, score_of};
    use crate::gitwrite::{GitStore, Identity};
    use crate::incident::Incident;
    use crate::source::Source;

    fn rel(text: &str) -> RelativePath {
        RelativePath::parse(text).unwrap()
    }

    fn make(files: &[(&str, &str)]) -> (tempfile::TempDir, WorkspaceRoot, Source) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("repo");
        let root = WorkspaceRoot::create(&path).unwrap();
        for (name, content) in files {
            root.write_file(&rel(name), content.as_bytes(), false, WriteMode::CreateNew).unwrap();
        }
        let source = Source::open(&path, None).unwrap();
        (directory, root, source)
    }

    const POOL: &str = "pub fn drain_queue(items: &mut Vec<u32>) {\n    items.clear();\n}\n\npub fn refresh_cache() {\n    let message = \"connection pool exhausted while waiting for a free slot\";\n    println!(\"{message}\");\n}\n";

    fn pool_files() -> Vec<(&'static str, &'static str)> {
        vec![
            ("src/pool/worker.rs", POOL),
            ("src/other/worker.rs", "pub fn idle() {}\n"),
            ("src/util.rs", "pub fn helper() {}\n"),
            ("tests/pool_test.rs", "fn pool() { assert!(true); }\n"),
            ("README.md", "# project\n"),
        ]
    }

    #[test]
    fn a_stack_frame_with_a_deeper_suffix_picks_the_right_file_among_same_names() {
        let (_guard, root, source) = make(&pool_files());
        let incident = Incident::from_description(
            "case",
            "thread 'main' panicked at /srv/app/current/src/pool/worker.rs:2:5:\nindex out of range",
        );
        let found = locate(&root, &source, &incident, &LocateOptions::default()).unwrap();
        assert_eq!(found.status, LocateStatus::Found);
        let top = &found.candidates[0];
        assert_eq!(top.path, "src/pool/worker.rs");
        assert_eq!(top.line, Some(2));
        assert_eq!(top.symbol.as_deref(), Some("drain_queue"));
        assert!(top.signals.iter().any(|signal| signal.kind == SignalKind::FrameLine));
        assert!(found.candidates.iter().all(|candidate| candidate.path != "src/other/worker.rs"));
    }

    #[test]
    fn symbols_and_log_messages_find_files_without_any_path() {
        let (_guard, root, source) = make(&pool_files());
        let incident = Incident::from_description(
            "case",
            "2026-12-20T10:15:03Z ERROR connection pool exhausted while waiting for a free slot (pid 3411)\nstalled in refresh_cache(",
        );
        let found = locate(&root, &source, &incident, &LocateOptions::default()).unwrap();
        assert_eq!(found.candidates[0].path, "src/pool/worker.rs");
        let kinds: Vec<SignalKind> =
            found.candidates[0].signals.iter().map(|signal| signal.kind).collect();
        assert!(kinds.contains(&SignalKind::Symbol));
        assert!(kinds.contains(&SignalKind::Message));
    }

    #[test]
    fn a_hit_in_a_test_file_weighs_less_than_a_hit_in_source() {
        let files = [
            ("src/a.rs", "fn a() { let m = \"retry budget spent for tenant\"; }\n"),
            ("tests/a_test.rs", "fn t() { assert_eq!(m, \"retry budget spent for tenant\"); }\n"),
        ];
        let (_guard, root, source) = make(&files);
        let incident = Incident::from_description("case", "WARN \"retry budget spent for tenant\"");
        let found = locate(&root, &source, &incident, &LocateOptions::default()).unwrap();
        assert_eq!(found.candidates[0].path, "src/a.rs");
    }

    #[test]
    fn an_incident_that_matches_nothing_says_not_found() {
        let (_guard, root, source) = make(&pool_files());
        let incident = Incident::from_description(
            "case",
            "Traceback:\n  File \"/opt/vendor/lib/unrelated.py\", line 9, in zzz_unknown\nValueError: boom",
        );
        let found = locate(&root, &source, &incident, &LocateOptions::default()).unwrap();
        assert!(matches!(found.status, LocateStatus::NotFound { .. }));
        assert_eq!(found.candidates.len(), 0);
        assert!(found.unresolved_paths.contains(&"/opt/vendor/lib/unrelated.py".to_owned()));
    }

    #[test]
    fn an_incident_without_facts_says_so_and_does_not_guess() {
        let (_guard, root, source) = make(&pool_files());
        let incident = Incident::from_description("case", "it is slow sometimes");
        let found = locate(&root, &source, &incident, &LocateOptions::default()).unwrap();
        let LocateStatus::NotFound { reason } = found.status else {
            panic!("expected not found");
        };
        assert!(reason.contains("no path"));
    }

    #[test]
    fn a_symbol_defined_in_many_files_is_generic_and_ignored() {
        let files: Vec<(String, String)> = (0..8)
            .map(|index| (format!("src/m{index}.rs"), "pub fn handler_run() {}\n".to_owned()))
            .collect();
        let refs: Vec<(&str, &str)> = files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        let (_guard, root, source) = make(&refs);
        let incident = Incident::from_description("case", "ERROR failed in handler_run(");
        let found = locate(&root, &source, &incident, &LocateOptions::default()).unwrap();
        assert_eq!(found.candidates.len(), 0);
        assert!(found.generic_terms.contains(&"handler_run".to_owned()));
    }

    #[test]
    fn renaming_every_name_in_the_repository_and_the_evidence_keeps_the_ranking() {
        let build = |app: &str, module: &str, func: &str| {
            let files = [
                (
                    format!("{app}/{module}/engine.rs"),
                    format!(
                        "pub fn {func}() {{ let m = \"{module} stalled waiting for lock\"; }}\n"
                    ),
                ),
                (format!("{app}/{module}/helpers.rs"), "pub fn assist() {}\n".to_owned()),
                (format!("{app}/misc.rs"), format!("pub fn {func}_wrapper() {{}}\n")),
            ];
            let refs: Vec<(&str, &str)> =
                files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
            let (guard, root, source) = make(&refs);
            let text = format!(
                "ERROR {module} stalled waiting for lock\n  at {func} ({app}/{module}/engine.rs:1:1)"
            );
            let incident = Incident::from_description("case", &text);
            let found = locate(&root, &source, &incident, &LocateOptions::default()).unwrap();
            drop(guard);
            found
        };
        let first = build("billing", "ledger", "post_entry");
        let second = build("catalog", "indexer", "rebuild_all");
        let shape = |location: &super::Location| -> Vec<(usize, u32, Strength)> {
            location
                .candidates
                .iter()
                .map(|candidate| {
                    (candidate.path.matches('/').count(), candidate.score, candidate.strength)
                })
                .collect()
        };
        assert_ne!(first.candidates.len(), 0);
        assert_eq!(shape(&first), shape(&second));
    }

    #[test]
    fn blame_and_recent_history_come_from_the_base_commit_without_author_names() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("repo");
        let root = WorkspaceRoot::create(&path).unwrap();
        root.write_file(&rel("src/pool/worker.rs"), POOL.as_bytes(), false, WriteMode::CreateNew)
            .unwrap();
        let store = GitStore::init(&path, "main").unwrap();
        let limits = crate::copy::CopyLimits::default();
        let tree = store.snapshot(&root, &limits).unwrap();
        let first = store
            .commit(&tree, &[], &Identity::placeholder(), 1_700_000_000, "add the pool worker")
            .unwrap();
        root.write_file(
            &rel("src/pool/worker.rs"),
            format!("{POOL}fn tweak() {{}}\n").as_bytes(),
            false,
            WriteMode::Replace,
        )
        .unwrap();
        let tree = store.snapshot(&root, &limits).unwrap();
        let second = store
            .commit(&tree, &[first], &Identity::placeholder(), 1_700_000_500, "tune the drain loop")
            .unwrap();
        store.set_branch("main", &second).unwrap();
        let source = Source::open(&path, None).unwrap();
        let incident = Incident::from_description(
            "case",
            "panicked at src/pool/worker.rs:2:5:\nindex out of range",
        )
        .with_onset(1_700_001_000_000);
        let found = locate(&root, &source, &incident, &LocateOptions::default()).unwrap();
        let top = &found.candidates[0];
        assert_eq!(
            top.blame.as_ref().map(|note| note.summary.as_str()),
            Some("add the pool worker")
        );
        assert_eq!(top.recent[0].summary, "tune the drain loop");
        assert!(top.signals.iter().any(|signal| signal.kind == SignalKind::RecentChange));
        let json = serde_json::to_string(&found).unwrap();
        assert!(!json.contains("Sysora Coder"));
        assert!(!json.contains("sysora.invalid"));
    }

    #[test]
    fn scoring_caps_each_kind_and_penalizes_ambiguous_names() {
        assert_eq!(path_weight(1, 1, 1), 100);
        assert_eq!(path_weight(3, 3, 1), 180);
        assert!(path_weight(1, 4, 1) < path_weight(2, 4, 1));
        assert!(path_weight(1, 1, 4) < path_weight(1, 1, 1));
        assert!(path_weight(1, 1, 50) >= 20);
        let many: Vec<super::Signal> = (0..10)
            .map(|index| super::Signal {
                kind: SignalKind::Key,
                weight: 30,
                detail: format!("{index}"),
            })
            .collect();
        assert_eq!(score_of(&many), SignalKind::Key.cap());
    }
}
