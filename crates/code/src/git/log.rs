use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, BinaryHeap, HashSet};
use std::time::{Duration, Instant};

use serde::Serialize;

use super::error::GitError;
use super::id::ObjectId;
use super::object::{Commit, Signature};
use super::repo::Repository;
use super::tree::{Change, DiffOptions};
use crate::path::RelativePath;

pub const MAX_LOG_COUNT: usize = 10_000;
const MAX_CHANGES_PER_COMMIT: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogOptions {
    pub max_count: usize,
    pub path: Option<RelativePath>,
    pub first_parent: bool,
    pub author: Option<String>,
    pub since: Option<i64>,
    pub until: Option<i64>,
    pub max_examined: usize,
    pub time_budget: Option<Duration>,
    pub with_changes: bool,
}

impl Default for LogOptions {
    fn default() -> Self {
        Self {
            max_count: 50,
            path: None,
            first_parent: false,
            author: None,
            since: None,
            until: None,
            max_examined: 100_000,
            time_budget: Some(Duration::from_secs(10)),
            with_changes: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Truncation {
    MaxCount,
    ExaminedLimit,
    TimeBudget,
    MissingObjects,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LogEntry {
    pub id: ObjectId,
    pub parents: Vec<ObjectId>,
    pub author: Signature,
    pub committer: Signature,
    pub summary: String,
    pub changes: Option<Vec<Change>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LogOutcome {
    pub entries: Vec<LogEntry>,
    pub examined: usize,
    pub truncated: Option<Truncation>,
    pub shallow_boundary: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AuthorSummary {
    pub name: String,
    pub email: String,
    pub commits: usize,
    pub first_time: i64,
    pub last_time: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FileActivity {
    pub path: RelativePath,
    pub commits: usize,
}

struct Pending {
    time: i64,
    sequence: Reverse<u64>,
    id: ObjectId,
    commit: Commit,
}

impl PartialEq for Pending {
    fn eq(&self, other: &Self) -> bool {
        self.time == other.time && self.sequence == other.sequence
    }
}

impl Eq for Pending {}

impl PartialOrd for Pending {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Pending {
    fn cmp(&self, other: &Self) -> Ordering {
        self.time.cmp(&other.time).then_with(|| self.sequence.cmp(&other.sequence))
    }
}

struct Simplified {
    show: bool,
    follow: Vec<ObjectId>,
    missing: bool,
}

impl Repository {
    pub fn log(&self, start: &ObjectId, options: &LogOptions) -> Result<LogOutcome, GitError> {
        let deadline = options.time_budget.map(|budget| Instant::now() + budget);
        let max_count = options.max_count.clamp(1, MAX_LOG_COUNT);
        let mut heap: BinaryHeap<Pending> = BinaryHeap::new();
        let mut seen: HashSet<ObjectId> = HashSet::new();
        let mut sequence = 0_u64;
        let first = self.commit(start)?;
        seen.insert(*start);
        heap.push(Pending {
            time: first.committer.time,
            sequence: Reverse(sequence),
            id: *start,
            commit: first,
        });
        let mut outcome = LogOutcome {
            entries: Vec::new(),
            examined: 0,
            truncated: None,
            shallow_boundary: false,
        };
        let mut missing = false;
        while let Some(pending) = heap.pop() {
            if outcome.examined >= options.max_examined {
                outcome.truncated = Some(Truncation::ExaminedLimit);
                break;
            }
            if deadline.is_some_and(|deadline| Instant::now() > deadline) {
                outcome.truncated = Some(Truncation::TimeBudget);
                break;
            }
            outcome.examined += 1;
            let Pending { id, commit, .. } = pending;
            if self.is_shallow_boundary(&id) {
                outcome.shallow_boundary = true;
            }
            let (show, follow) = match &options.path {
                Some(path) => {
                    let simplified = self.simplify(&commit, path)?;
                    missing |= simplified.missing;
                    (simplified.show, simplified.follow)
                }
                None => (true, commit.parents.clone()),
            };
            if show && matches_filters(&commit, options) {
                if outcome.entries.len() >= max_count {
                    outcome.truncated = Some(Truncation::MaxCount);
                    break;
                }
                let changes = if options.with_changes {
                    let diff = DiffOptions {
                        pathspec: options.path.clone(),
                        detect_renames: true,
                        max_changes: MAX_CHANGES_PER_COMMIT,
                    };
                    Some(self.diff_commit(&id, &diff)?.changes)
                } else {
                    None
                };
                outcome.entries.push(LogEntry {
                    id,
                    parents: commit.parents.clone(),
                    author: commit.author.clone(),
                    committer: commit.committer.clone(),
                    summary: commit.summary().to_owned(),
                    changes,
                });
            }
            let follow =
                if options.first_parent { &follow[..follow.len().min(1)] } else { &follow };
            for parent in follow {
                if !seen.insert(*parent) {
                    continue;
                }
                match self.commit(parent) {
                    Ok(parent_commit) => {
                        sequence += 1;
                        heap.push(Pending {
                            time: parent_commit.committer.time,
                            sequence: Reverse(sequence),
                            id: *parent,
                            commit: parent_commit,
                        });
                    }
                    Err(GitError::MissingObject { .. }) => missing = true,
                    Err(error) => return Err(error),
                }
            }
        }
        if outcome.truncated.is_none() && missing {
            outcome.truncated = Some(Truncation::MissingObjects);
        }
        Ok(outcome)
    }

    fn simplify(&self, commit: &Commit, path: &RelativePath) -> Result<Simplified, GitError> {
        let current = self.entry_in_tree(&commit.tree, path)?.map(|entry| (entry.id, entry.mode));
        if commit.parents.is_empty() {
            return Ok(Simplified { show: current.is_some(), follow: Vec::new(), missing: false });
        }
        let mut missing = false;
        for parent in &commit.parents {
            let parent_commit = match self.commit(parent) {
                Ok(parent_commit) => parent_commit,
                Err(GitError::MissingObject { .. }) => {
                    missing = true;
                    continue;
                }
                Err(error) => return Err(error),
            };
            let before =
                self.entry_in_tree(&parent_commit.tree, path)?.map(|entry| (entry.id, entry.mode));
            if before == current {
                return Ok(Simplified { show: false, follow: vec![*parent], missing });
            }
        }
        Ok(Simplified { show: true, follow: commit.parents.clone(), missing })
    }
}

fn matches_filters(commit: &Commit, options: &LogOptions) -> bool {
    let time = commit.committer.time;
    if options.since.is_some_and(|since| time < since)
        || options.until.is_some_and(|until| time > until)
    {
        return false;
    }
    match &options.author {
        Some(needle) => {
            let needle = needle.to_lowercase();
            commit.author.name.to_lowercase().contains(&needle)
                || commit.author.email.to_lowercase().contains(&needle)
        }
        None => true,
    }
}

pub fn summarize_authors(entries: &[LogEntry]) -> Vec<AuthorSummary> {
    let mut by_email: BTreeMap<String, AuthorSummary> = BTreeMap::new();
    for entry in entries {
        let key = entry.author.email.to_lowercase();
        let time = entry.author.time;
        by_email
            .entry(key)
            .and_modify(|summary| {
                summary.commits += 1;
                summary.first_time = summary.first_time.min(time);
                summary.last_time = summary.last_time.max(time);
            })
            .or_insert_with(|| AuthorSummary {
                name: entry.author.name.clone(),
                email: entry.author.email.clone(),
                commits: 1,
                first_time: time,
                last_time: time,
            });
    }
    let mut summaries: Vec<AuthorSummary> = by_email.into_values().collect();
    summaries.sort_by(|left, right| {
        right.commits.cmp(&left.commits).then_with(|| left.email.cmp(&right.email))
    });
    summaries
}

pub fn summarize_files(entries: &[LogEntry], limit: usize) -> Vec<FileActivity> {
    let mut counts: BTreeMap<&RelativePath, usize> = BTreeMap::new();
    for entry in entries {
        for change in entry.changes.iter().flatten() {
            *counts.entry(change.path()).or_default() += 1;
        }
    }
    let mut activity: Vec<FileActivity> = counts
        .into_iter()
        .map(|(path, commits)| FileActivity { path: path.clone(), commits })
        .collect();
    activity.sort_by(|left, right| {
        right.commits.cmp(&left.commits).then_with(|| left.path.cmp(&right.path))
    });
    activity.truncate(limit);
    activity
}
