use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, BinaryHeap, HashMap};
use std::time::{Duration, Instant};

use serde::Serialize;
use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};

use super::error::GitError;
use super::id::ObjectId;
use super::log::Truncation;
use super::object::Signature;
use super::repo::Repository;
use super::tree::{Change, DiffOptions};
use crate::path::RelativePath;

const BINARY_PROBE_BYTES: usize = 8000;
const MAX_LINE_TEXT_BYTES: usize = 2000;
const RENAME_DIFF_LIMIT: usize = 5000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlameOptions {
    pub max_file_bytes: u64,
    pub max_lines: usize,
    pub max_commits: usize,
    pub time_budget: Option<Duration>,
    pub follow_renames: bool,
    pub line_range: Option<(usize, usize)>,
}

impl Default for BlameOptions {
    fn default() -> Self {
        Self {
            max_file_bytes: 2 * 1024 * 1024,
            max_lines: 50_000,
            max_commits: 5_000,
            time_budget: Some(Duration::from_secs(20)),
            follow_renames: true,
            line_range: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BlameLine {
    pub line: usize,
    pub commit: Option<ObjectId>,
    pub original_line: Option<usize>,
    pub path: Option<RelativePath>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BlameCommit {
    pub author: Signature,
    pub summary: String,
    pub history_ends_here: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BlameOutcome {
    pub path: RelativePath,
    pub commit: ObjectId,
    pub lines: Vec<BlameLine>,
    pub commits: BTreeMap<ObjectId, BlameCommit>,
    pub examined: usize,
    pub complete: bool,
    pub stopped: Option<Truncation>,
}

struct Suspect {
    commit: ObjectId,
    path: RelativePath,
    blob: ObjectId,
    lines: Vec<(usize, usize)>,
}

type SuspectKey = (ObjectId, RelativePath);

#[derive(Eq, PartialEq)]
struct Queued {
    time: i64,
    sequence: Reverse<u64>,
    key: SuspectKey,
}

impl Ord for Queued {
    fn cmp(&self, other: &Self) -> Ordering {
        self.time.cmp(&other.time).then_with(|| self.sequence.cmp(&other.sequence))
    }
}

impl PartialOrd for Queued {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn looks_binary(data: &[u8]) -> bool {
    data[..data.len().min(BINARY_PROBE_BYTES)].contains(&0)
}

fn split_lines(data: &[u8]) -> Vec<&[u8]> {
    let mut lines: Vec<&[u8]> = data.split(|byte| *byte == b'\n').collect();
    if lines.last().is_some_and(|last| last.is_empty()) {
        lines.pop();
    }
    lines
}

fn line_text(line: &[u8]) -> String {
    let mut end = line.len().min(MAX_LINE_TEXT_BYTES);
    while end > 0 && end < line.len() && (line[end] & 0xC0) == 0x80 {
        end -= 1;
    }
    let mut text = String::from_utf8_lossy(&line[..end]).into_owned();
    if end < line.len() {
        text.push('…');
    }
    text
}

fn line_map(old: &[&[u8]], new: &[&[u8]], deadline: Option<Instant>) -> Vec<Option<usize>> {
    let mut map = vec![None; new.len()];
    for operation in capture_diff_slices_deadline(Algorithm::Myers, old, new, deadline) {
        if let DiffOp::Equal { old_index, new_index, len } = operation {
            for offset in 0..len {
                map[new_index + offset] = Some(old_index + offset);
            }
        }
    }
    map
}

struct Attribution {
    commit: ObjectId,
    original_line: usize,
    path: RelativePath,
}

type LinePairs = Vec<(usize, usize)>;

struct Blamer<'a> {
    repository: &'a Repository,
    options: &'a BlameOptions,
    deadline: Option<Instant>,
    pending: HashMap<SuspectKey, Suspect>,
    queue: BinaryHeap<Queued>,
    sequence: u64,
    attributions: Vec<Option<Attribution>>,
    commits: BTreeMap<ObjectId, BlameCommit>,
    examined: usize,
}

impl Blamer<'_> {
    fn enqueue(&mut self, suspect: Suspect, time: i64) {
        let key = (suspect.commit, suspect.path.clone());
        if let Some(existing) = self.pending.get_mut(&key) {
            existing.lines.extend(suspect.lines);
            return;
        }
        self.sequence += 1;
        self.pending.insert(key.clone(), suspect);
        self.queue.push(Queued { time, sequence: Reverse(self.sequence), key });
    }

    fn run(&mut self) -> Result<Option<Truncation>, GitError> {
        while let Some(next) = self.queue.pop() {
            if self.examined >= self.options.max_commits {
                return Ok(Some(Truncation::ExaminedLimit));
            }
            if self.deadline.is_some_and(|deadline| Instant::now() > deadline) {
                return Ok(Some(Truncation::TimeBudget));
            }
            let Some(suspect) = self.pending.remove(&next.key) else {
                continue;
            };
            self.examined += 1;
            self.process(suspect)?;
        }
        Ok(None)
    }

    fn split_for_parent(
        &self,
        remaining: LinePairs,
        current_lines: &[&[u8]],
        parent_blob: &ObjectId,
    ) -> (LinePairs, LinePairs) {
        let Ok(parent_data) = self.repository.blob(parent_blob, self.options.max_file_bytes) else {
            return (Vec::new(), remaining);
        };
        if looks_binary(&parent_data.data) {
            return (Vec::new(), remaining);
        }
        let parent_lines = split_lines(&parent_data.data);
        let map = line_map(&parent_lines, current_lines, self.deadline);
        let mut passed = Vec::new();
        let mut kept = Vec::new();
        for (final_index, local) in remaining {
            match map.get(local).copied().flatten() {
                Some(parent_local) => passed.push((final_index, parent_local)),
                None => kept.push((final_index, local)),
            }
        }
        (passed, kept)
    }

    fn process(&mut self, mut suspect: Suspect) -> Result<(), GitError> {
        suspect.lines.sort_by_key(|(_, local)| *local);
        suspect.lines.dedup();
        let commit = self.repository.commit(&suspect.commit)?;
        let current = self.repository.blob(&suspect.blob, self.options.max_file_bytes)?;
        let current_lines = split_lines(&current.data);
        let mut remaining = std::mem::take(&mut suspect.lines);
        for parent in &commit.parents {
            if remaining.is_empty() {
                break;
            }
            let Some((parent_path, parent_blob)) = self.repository.counterpart_in_parent(
                parent,
                &commit.tree,
                &suspect.path,
                self.options.follow_renames,
            )?
            else {
                continue;
            };
            let (passed, kept) = if parent_blob == suspect.blob {
                (std::mem::take(&mut remaining), Vec::new())
            } else {
                self.split_for_parent(std::mem::take(&mut remaining), &current_lines, &parent_blob)
            };
            remaining = kept;
            if passed.is_empty() {
                continue;
            }
            let parent_time = self.repository.commit(parent)?.committer.time;
            let next =
                Suspect { commit: *parent, path: parent_path, blob: parent_blob, lines: passed };
            self.enqueue(next, parent_time);
        }
        if !remaining.is_empty() {
            self.commits.entry(suspect.commit).or_insert_with(|| BlameCommit {
                author: commit.author.clone(),
                summary: commit.summary().to_owned(),
                history_ends_here: commit.parents.is_empty(),
            });
        }
        for (final_index, local) in remaining {
            self.attributions[final_index] = Some(Attribution {
                commit: suspect.commit,
                original_line: local + 1,
                path: suspect.path.clone(),
            });
        }
        Ok(())
    }
}

impl Repository {
    pub fn blame(
        &self,
        revision: &ObjectId,
        path: &RelativePath,
        options: &BlameOptions,
    ) -> Result<BlameOutcome, GitError> {
        let entry = self
            .entry_at(revision, path)?
            .filter(|entry| !entry.is_tree())
            .ok_or_else(|| GitError::PathMissing { path: path.to_string() })?;
        let blob = self.blob(&entry.id, options.max_file_bytes)?;
        if looks_binary(&blob.data) {
            return Err(GitError::BinaryFile { path: path.to_string() });
        }
        let final_lines = split_lines(&blob.data);
        if final_lines.len() > options.max_lines {
            return Err(GitError::LimitExceeded {
                what: "lines to attribute",
                limit: options.max_lines as u64,
            });
        }
        let (first, last) = match options.line_range {
            Some((first, last)) => (first.max(1) - 1, last.min(final_lines.len())),
            None => (0, final_lines.len()),
        };
        let last = last.max(first);
        let mut blamer = Blamer {
            repository: self,
            options,
            deadline: options.time_budget.map(|budget| Instant::now() + budget),
            pending: HashMap::new(),
            queue: BinaryHeap::new(),
            sequence: 0,
            attributions: (0..final_lines.len()).map(|_| None).collect(),
            commits: BTreeMap::new(),
            examined: 0,
        };
        let start_time = self.commit(revision)?.committer.time;
        blamer.enqueue(
            Suspect {
                commit: *revision,
                path: path.clone(),
                blob: entry.id,
                lines: (first..last).map(|index| (index, index)).collect(),
            },
            start_time,
        );
        let stopped = blamer.run()?;
        let lines: Vec<BlameLine> = (first..last)
            .map(|index| {
                let attribution = blamer.attributions[index].as_ref();
                BlameLine {
                    line: index + 1,
                    commit: attribution.map(|found| found.commit),
                    original_line: attribution.map(|found| found.original_line),
                    path: attribution.map(|found| found.path.clone()),
                    text: line_text(final_lines[index]),
                }
            })
            .collect();
        let complete = lines.iter().all(|line| line.commit.is_some());
        Ok(BlameOutcome {
            path: path.clone(),
            commit: *revision,
            lines,
            commits: blamer.commits,
            examined: blamer.examined,
            complete,
            stopped,
        })
    }

    fn counterpart_in_parent(
        &self,
        parent: &ObjectId,
        child_tree: &ObjectId,
        path: &RelativePath,
        follow_renames: bool,
    ) -> Result<Option<(RelativePath, ObjectId)>, GitError> {
        let parent_commit = match self.commit(parent) {
            Ok(commit) => commit,
            Err(GitError::MissingObject { .. }) => return Ok(None),
            Err(error) => return Err(error),
        };
        if let Some(entry) = self.entry_in_tree(&parent_commit.tree, path)?
            && !entry.is_tree()
        {
            return Ok(Some((path.clone(), entry.id)));
        }
        if !follow_renames {
            return Ok(None);
        }
        let diff = self.diff_trees(
            Some(&parent_commit.tree),
            Some(child_tree),
            &DiffOptions { pathspec: None, detect_renames: true, max_changes: RENAME_DIFF_LIMIT },
        )?;
        for change in diff.changes {
            if let Change::Renamed { from, to, id, .. } = change
                && &to == path
            {
                return Ok(Some((from, id)));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::{line_text, looks_binary, split_lines};

    #[test]
    fn lines_are_split_without_the_final_empty_element() {
        assert_eq!(split_lines(b"a\nb\n"), vec![b"a".as_slice(), b"b".as_slice()]);
        assert_eq!(split_lines(b"a\nb"), vec![b"a".as_slice(), b"b".as_slice()]);
        assert_eq!(split_lines(b"a\n\n"), vec![b"a".as_slice(), b"".as_slice()]);
        assert_eq!(split_lines(b"").len(), 0);
    }

    #[test]
    fn binary_content_is_recognised_by_a_nul_byte() {
        assert!(looks_binary(b"ab\0cd"));
        assert!(!looks_binary(b"plain text\n"));
    }

    #[test]
    fn line_text_is_bounded_on_a_character_boundary() {
        let long = "é".repeat(3000);
        let text = line_text(long.as_bytes());
        assert!(text.len() <= 2000 + '…'.len_utf8());
        assert!(text.ends_with('…'));
        assert_eq!(line_text(b"short"), "short");
    }
}
