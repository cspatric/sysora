use std::fmt::Write as _;
use std::time::Duration;

use super::testkit::{FILE_MODE, Fixture, RealRepository, TREE_MODE};
use super::{
    BlameOptions, Change, DiffOptions, GitError, GitLimits, Head, LogOptions, ObjectKind,
    Repository, StatusKind, StatusOptions, Truncation, summarize_authors,
};
use crate::path::RelativePath;

fn rel(text: &str) -> RelativePath {
    RelativePath::parse(text).unwrap()
}

fn linear_history(fixture: &Fixture) -> Vec<super::ObjectId> {
    let first = fixture.commit(
        &[("f.txt", "one\ntwo\nthree\n"), ("keep.txt", "k\n")],
        &[],
        "Alice",
        100,
        "first",
    );
    let second = fixture.commit(
        &[("f.txt", "one\ntwo changed\nthree\nfour\n"), ("keep.txt", "k\n")],
        &[first],
        "Bob",
        200,
        "second",
    );
    let third = fixture.commit(
        &[("f.txt", "zero\none\ntwo changed\nthree\nfour\n"), ("keep.txt", "k\n")],
        &[second],
        "Carol",
        300,
        "third",
    );
    fixture.set_ref("refs/heads/main", third);
    vec![first, second, third]
}

#[test]
fn opening_a_repository_reports_its_layout() {
    let fixture = Fixture::new();
    linear_history(&fixture);
    let repository = fixture.open();
    let info = repository.info();
    assert!(info.work_tree.is_some());
    assert!(!info.linked_worktree);
    assert!(!info.shallow);
    assert!(!info.uses_alternates);
    assert_eq!(info.packs, 0);
    assert!(matches!(repository.head().unwrap(), Head::Branch { .. }));
}

#[test]
fn a_directory_that_is_not_a_repository_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    assert!(matches!(Repository::open(directory.path()), Err(GitError::NotARepository { .. })));
    let missing = directory.path().join("missing");
    assert!(matches!(Repository::open(&missing), Err(GitError::NotARepository { .. })));
}

#[test]
fn revisions_resolve_names_suffixes_and_paths() {
    let fixture = Fixture::new();
    let ids = linear_history(&fixture);
    fixture.set_ref("refs/tags/v1", ids[0]);
    let repository = fixture.open();
    assert_eq!(repository.resolve("HEAD").unwrap(), ids[2]);
    assert_eq!(repository.resolve("@").unwrap(), ids[2]);
    assert_eq!(repository.resolve("main").unwrap(), ids[2]);
    assert_eq!(repository.resolve("refs/heads/main").unwrap(), ids[2]);
    assert_eq!(repository.resolve("v1").unwrap(), ids[0]);
    assert_eq!(repository.resolve("HEAD~1").unwrap(), ids[1]);
    assert_eq!(repository.resolve("HEAD~2").unwrap(), ids[0]);
    assert_eq!(repository.resolve("HEAD^^").unwrap(), ids[0]);
    assert_eq!(repository.resolve("HEAD^1").unwrap(), ids[1]);
    assert_eq!(repository.resolve("HEAD~0").unwrap(), ids[2]);
    assert_eq!(repository.resolve(&ids[1].to_hex()).unwrap(), ids[1]);
    assert_eq!(repository.resolve(&ids[1].to_hex()[..8]).unwrap(), ids[1]);
    let tree = repository.commit(&ids[2]).unwrap().tree;
    assert_eq!(repository.resolve("HEAD^{tree}").unwrap(), tree);
    assert_eq!(repository.resolve("HEAD:").unwrap(), tree);
    let blob = repository.resolve("HEAD:f.txt").unwrap();
    assert_eq!(
        repository.blob(&blob, 1000).unwrap().data,
        b"zero\none\ntwo changed\nthree\nfour\n"
    );
    assert_eq!(repository.read_object(&blob).unwrap().kind, ObjectKind::Blob);
}

#[test]
fn unsupported_or_invalid_revisions_are_explained_not_guessed() {
    let fixture = Fixture::new();
    linear_history(&fixture);
    let repository = fixture.open();
    for spec in [
        "",
        "HEAD@{1}",
        "main..HEAD",
        ":f.txt",
        "HEAD~x",
        "HEAD^3",
        "HEAD~9",
        "nonexistent",
        "HEAD:missing.txt",
        "HEAD:../etc/passwd",
        "HEAD:/etc/passwd",
        "ab",
        "zzzz",
        "refs/heads/../x",
    ] {
        assert!(repository.resolve(spec).is_err(), "{spec:?} must not resolve");
    }
    let long = "a".repeat(2000);
    assert!(repository.resolve(&long).is_err());
}

#[test]
fn an_ambiguous_abbreviation_is_an_error() {
    let fixture = Fixture::new();
    let mut by_prefix: std::collections::HashMap<String, super::ObjectId> =
        std::collections::HashMap::new();
    let mut pair = None;
    for index in 0..20_000 {
        let id = fixture.blob(format!("content {index}").as_bytes());
        let prefix = id.to_hex()[..4].to_owned();
        if let Some(previous) = by_prefix.insert(prefix.clone(), id) {
            pair = Some((prefix, previous, id));
            break;
        }
    }
    let (prefix, first, second) = pair.unwrap();
    let repository = fixture.open();
    match repository.resolve(&prefix) {
        Err(GitError::BadRevision { reason, .. }) => assert!(reason.contains("ambiguous")),
        other => panic!("expected an ambiguity error, got {other:?}"),
    }
    let mut length = 4;
    while first.to_hex()[..length] == second.to_hex()[..length] {
        length += 1;
    }
    assert_eq!(repository.resolve(&first.to_hex()[..length]).unwrap(), first);
}

#[test]
fn history_is_listed_newest_first_with_bounds() {
    let fixture = Fixture::new();
    let ids = linear_history(&fixture);
    let repository = fixture.open();
    let outcome = repository.log(&ids[2], &LogOptions::default()).unwrap();
    let listed: Vec<_> = outcome.entries.iter().map(|entry| entry.id).collect();
    assert_eq!(listed, vec![ids[2], ids[1], ids[0]]);
    assert_eq!(outcome.entries[0].summary, "third");
    assert_eq!(outcome.truncated, None);

    let limited =
        repository.log(&ids[2], &LogOptions { max_count: 2, ..LogOptions::default() }).unwrap();
    assert_eq!(limited.entries.len(), 2);
    assert_eq!(limited.truncated, Some(Truncation::MaxCount));

    let examined =
        repository.log(&ids[2], &LogOptions { max_examined: 1, ..LogOptions::default() }).unwrap();
    assert_eq!(examined.truncated, Some(Truncation::ExaminedLimit));

    let by_author = repository
        .log(&ids[2], &LogOptions { author: Some("bob".to_owned()), ..LogOptions::default() })
        .unwrap();
    assert_eq!(by_author.entries.len(), 1);
    assert_eq!(by_author.entries[0].summary, "second");

    let window = repository
        .log(&ids[2], &LogOptions { since: Some(150), until: Some(250), ..LogOptions::default() })
        .unwrap();
    assert_eq!(window.entries.len(), 1);

    let expired = repository
        .log(&ids[2], &LogOptions { time_budget: Some(Duration::ZERO), ..LogOptions::default() })
        .unwrap();
    assert_eq!(expired.truncated, Some(Truncation::TimeBudget));
}

#[test]
fn a_path_filter_follows_the_history_of_that_path_only() {
    let fixture = Fixture::new();
    let ids = linear_history(&fixture);
    let repository = fixture.open();
    let options = LogOptions { path: Some(rel("keep.txt")), ..LogOptions::default() };
    let outcome = repository.log(&ids[2], &options).unwrap();
    let listed: Vec<_> = outcome.entries.iter().map(|entry| entry.id).collect();
    assert_eq!(listed, vec![ids[0]]);
    let options =
        LogOptions { path: Some(rel("f.txt")), with_changes: true, ..LogOptions::default() };
    let outcome = repository.log(&ids[2], &options).unwrap();
    assert_eq!(outcome.entries.len(), 3);
    let changes = outcome.entries[1].changes.as_ref().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].label(), "modified");
    let authors = summarize_authors(&outcome.entries);
    assert_eq!(authors.len(), 3);
}

#[test]
fn merges_follow_git_history_simplification() {
    let fixture = Fixture::new();
    let root = fixture.commit(&[("a.txt", "a\n")], &[], "Alice", 1, "root");
    let side = fixture.commit(&[("a.txt", "a\n"), ("b.txt", "b\n")], &[root], "Bob", 2, "side");
    let main = fixture.commit(&[("a.txt", "a2\n")], &[root], "Carol", 3, "main");
    let merge =
        fixture.commit(&[("a.txt", "a2\n"), ("b.txt", "b\n")], &[main, side], "Dave", 4, "merge");
    let repository = fixture.open();
    let all = repository.log(&merge, &LogOptions::default()).unwrap();
    assert_eq!(
        all.entries.iter().map(|entry| entry.id).collect::<Vec<_>>(),
        vec![merge, main, side, root]
    );
    let b = repository
        .log(&merge, &LogOptions { path: Some(rel("b.txt")), ..LogOptions::default() })
        .unwrap();
    assert_eq!(b.entries.iter().map(|entry| entry.id).collect::<Vec<_>>(), vec![side]);
    let a = repository
        .log(&merge, &LogOptions { path: Some(rel("a.txt")), ..LogOptions::default() })
        .unwrap();
    assert_eq!(a.entries.iter().map(|entry| entry.id).collect::<Vec<_>>(), vec![main, root]);
    let first_parent = repository
        .log(&merge, &LogOptions { first_parent: true, ..LogOptions::default() })
        .unwrap();
    assert_eq!(
        first_parent.entries.iter().map(|entry| entry.id).collect::<Vec<_>>(),
        vec![merge, main, root]
    );
}

#[test]
fn a_shallow_boundary_is_reported_not_treated_as_corruption() {
    let fixture = Fixture::new();
    let ids = linear_history(&fixture);
    std::fs::write(fixture.git_dir().join("shallow"), format!("{}\n", ids[1])).unwrap();
    let repository = fixture.open();
    assert!(repository.info().shallow);
    let outcome = repository.log(&ids[2], &LogOptions::default()).unwrap();
    assert_eq!(outcome.entries.len(), 2);
    assert!(outcome.shallow_boundary);
}

#[test]
fn a_missing_parent_marks_the_history_as_truncated() {
    let fixture = Fixture::new();
    let missing = fixture.blob(b"not a commit").to_hex();
    let tree = fixture.tree(&[]);
    let orphan = fixture.write_object(
        ObjectKind::Commit,
        format!(
            "tree {tree}\nparent {}\nauthor A <a@example.com> 5 +0000\ncommitter A <a@example.com> 5 +0000\n\nx\n",
            "1".repeat(40)
        )
        .as_bytes(),
    );
    let _ = missing;
    let repository = fixture.open();
    let outcome = repository.log(&orphan, &LogOptions::default()).unwrap();
    assert_eq!(outcome.entries.len(), 1);
    assert_eq!(outcome.truncated, Some(Truncation::MissingObjects));
}

#[test]
fn diffs_report_additions_deletions_modifications_and_exact_renames() {
    let fixture = Fixture::new();
    let before = fixture.commit(
        &[
            ("same.txt", "s\n"),
            ("old/name.rs", "fn main() {}\n"),
            ("gone.txt", "g\n"),
            ("edit.txt", "1\n"),
        ],
        &[],
        "Alice",
        1,
        "before",
    );
    let after = fixture.commit(
        &[
            ("same.txt", "s\n"),
            ("new/name.rs", "fn main() {}\n"),
            ("added.txt", "a\n"),
            ("edit.txt", "2\n"),
        ],
        &[before],
        "Alice",
        2,
        "after",
    );
    let repository = fixture.open();
    let outcome = repository.diff_commit(&after, &DiffOptions::default()).unwrap();
    let labels: Vec<_> =
        outcome.changes.iter().map(|change| (change.label(), change.path().to_string())).collect();
    assert_eq!(
        labels,
        vec![
            ("added", "added.txt".to_owned()),
            ("modified", "edit.txt".to_owned()),
            ("deleted", "gone.txt".to_owned()),
            ("renamed", "new/name.rs".to_owned()),
        ]
    );
    assert!(
        matches!(&outcome.changes[3], Change::Renamed { from, .. } if from.as_str() == "old/name.rs")
    );
    let without = repository
        .diff_commit(&after, &DiffOptions { detect_renames: false, ..DiffOptions::default() })
        .unwrap();
    assert_eq!(without.changes.len(), 5);
    let scoped = repository
        .diff_commit(
            &after,
            &DiffOptions { pathspec: Some(rel("edit.txt")), ..DiffOptions::default() },
        )
        .unwrap();
    assert_eq!(scoped.changes.len(), 1);
    let capped = repository
        .diff_commit(&after, &DiffOptions { max_changes: 2, ..DiffOptions::default() })
        .unwrap();
    assert!(capped.truncated);
    assert_eq!(capped.changes.len(), 2);
}

#[test]
fn empty_files_are_never_paired_as_renames() {
    let fixture = Fixture::new();
    let before = fixture.commit(&[("a", "")], &[], "Alice", 1, "before");
    let after = fixture.commit(&[("b", "")], &[before], "Alice", 2, "after");
    let repository = fixture.open();
    let outcome = repository.diff_commit(&after, &DiffOptions::default()).unwrap();
    let labels: Vec<_> = outcome.changes.iter().map(Change::label).collect();
    assert_eq!(labels, ["deleted", "added"]);
}

#[test]
fn a_replaced_file_and_directory_are_both_reported() {
    let fixture = Fixture::new();
    let before = fixture.commit(&[("x", "file\n"), ("y/inner.txt", "i\n")], &[], "A", 1, "before");
    let after =
        fixture.commit(&[("x/inner.txt", "i\n"), ("y", "file\n")], &[before], "A", 2, "after");
    let repository = fixture.open();
    let outcome = repository
        .diff_commit(&after, &DiffOptions { detect_renames: false, ..DiffOptions::default() })
        .unwrap();
    let labels: Vec<_> =
        outcome.changes.iter().map(|change| (change.label(), change.path().to_string())).collect();
    assert_eq!(
        labels,
        vec![
            ("deleted", "x".to_owned()),
            ("added", "x/inner.txt".to_owned()),
            ("added", "y".to_owned()),
            ("deleted", "y/inner.txt".to_owned()),
        ]
    );
}

#[test]
fn blame_attributes_each_line_to_the_commit_that_introduced_it() {
    let fixture = Fixture::new();
    let ids = linear_history(&fixture);
    let repository = fixture.open();
    let outcome = repository.blame(&ids[2], &rel("f.txt"), &BlameOptions::default()).unwrap();
    assert!(outcome.complete);
    let attributed: Vec<_> = outcome
        .lines
        .iter()
        .map(|line| (line.text.as_str(), line.commit.unwrap(), line.original_line.unwrap()))
        .collect();
    assert_eq!(
        attributed,
        vec![
            ("zero", ids[2], 1),
            ("one", ids[0], 1),
            ("two changed", ids[1], 2),
            ("three", ids[0], 3),
            ("four", ids[1], 4),
        ]
    );
    assert_eq!(outcome.commits[&ids[0]].author.name, "Alice");
    assert!(outcome.commits[&ids[0]].history_ends_here);
    assert!(!outcome.commits[&ids[2]].history_ends_here);
    let ranged = repository
        .blame(
            &ids[2],
            &rel("f.txt"),
            &BlameOptions { line_range: Some((2, 3)), ..BlameOptions::default() },
        )
        .unwrap();
    assert_eq!(ranged.lines.len(), 2);
    assert_eq!(ranged.lines[0].line, 2);
}

#[test]
fn blame_follows_an_exact_rename_and_stops_honestly_when_out_of_budget() {
    let fixture = Fixture::new();
    let first = fixture.commit(&[("old.txt", "alpha\nbeta\n")], &[], "Alice", 1, "create");
    let second = fixture.commit(&[("new.txt", "alpha\nbeta\n")], &[first], "Bob", 2, "rename");
    let third =
        fixture.commit(&[("new.txt", "alpha\nbeta\ngamma\n")], &[second], "Carol", 3, "extend");
    let repository = fixture.open();
    let outcome = repository.blame(&third, &rel("new.txt"), &BlameOptions::default()).unwrap();
    assert_eq!(outcome.lines[0].commit, Some(first));
    assert_eq!(outcome.lines[0].path.as_ref().unwrap().as_str(), "old.txt");
    assert_eq!(outcome.lines[2].commit, Some(third));
    let without = repository
        .blame(
            &third,
            &rel("new.txt"),
            &BlameOptions { follow_renames: false, ..BlameOptions::default() },
        )
        .unwrap();
    assert_eq!(without.lines[0].commit, Some(second));
    let budget = repository
        .blame(&third, &rel("new.txt"), &BlameOptions { max_commits: 1, ..BlameOptions::default() })
        .unwrap();
    assert!(!budget.complete);
    assert_eq!(budget.stopped, Some(Truncation::ExaminedLimit));
    assert!(budget.lines.iter().any(|line| line.commit.is_none()));
}

#[test]
fn blame_refuses_binary_missing_and_oversized_files() {
    let fixture = Fixture::new();
    let blob_tree = fixture.tree_from(&[
        ("bin", b"ab\0cd".as_slice(), FILE_MODE),
        ("big.txt", "x\n".repeat(100).as_bytes(), FILE_MODE),
    ]);
    let commit = fixture.commit_tree(blob_tree, &[], "A", 1, "bin");
    let repository = fixture.open();
    assert!(matches!(
        repository.blame(&commit, &rel("bin"), &BlameOptions::default()),
        Err(GitError::BinaryFile { .. })
    ));
    assert!(matches!(
        repository.blame(&commit, &rel("missing"), &BlameOptions::default()),
        Err(GitError::PathMissing { .. })
    ));
    assert!(matches!(
        repository.blame(
            &commit,
            &rel("big.txt"),
            &BlameOptions { max_file_bytes: 10, ..BlameOptions::default() }
        ),
        Err(GitError::ObjectTooLarge { .. })
    ));
    assert!(matches!(
        repository.blame(
            &commit,
            &rel("big.txt"),
            &BlameOptions { max_lines: 10, ..BlameOptions::default() }
        ),
        Err(GitError::LimitExceeded { .. })
    ));
}

#[test]
fn hostile_tree_entries_are_skipped_and_counted() {
    let fixture = Fixture::new();
    let blob = fixture.blob(b"x");
    let mut data = Vec::new();
    for (mode, name) in [
        (0o100_644_u32, b"ok.txt".as_slice()),
        (0o100_644, b".."),
        (0o100_644, b".git"),
        (0o100_644, b"a\\b"),
        (0o100_644, b"bad\xff"),
        (0o100_644, b"GIT~1"),
        (0o100_644, b".\xe2\x80\x8bgit"),
    ] {
        data.extend_from_slice(format!("{mode:o} ").as_bytes());
        data.extend_from_slice(name);
        data.push(0);
        data.extend_from_slice(blob.as_bytes());
    }
    let tree = fixture.write_object(ObjectKind::Tree, &data);
    let repository = fixture.open();
    let listing = repository.list_tree(&tree, None, 100).unwrap();
    let names: Vec<_> = listing.files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(names, vec!["ok.txt"]);
    assert_eq!(listing.skipped_names, 6);
}

#[test]
fn tree_listings_are_bounded_and_can_start_below_the_root() {
    let fixture = Fixture::new();
    let files: Vec<(String, Vec<u8>, u32)> = (0..30)
        .map(|index| (format!("dir/file{index:02}.txt"), vec![b'x'], FILE_MODE))
        .chain(std::iter::once(("top.txt".to_owned(), vec![b'y'], FILE_MODE)))
        .collect();
    let borrowed: Vec<(&str, &[u8], u32)> = files
        .iter()
        .map(|(path, content, mode)| (path.as_str(), content.as_slice(), *mode))
        .collect();
    let tree = fixture.tree_from(&borrowed);
    let repository = fixture.open();
    let full = repository.list_tree(&tree, None, 1000).unwrap();
    assert_eq!(full.files.len(), 31);
    assert!(!full.truncated);
    let mut sorted: Vec<_> = full.files.iter().map(|file| file.path.clone()).collect();
    let listed = sorted.clone();
    sorted.sort();
    assert_eq!(listed, sorted);
    let capped = repository.list_tree(&tree, None, 5).unwrap();
    assert_eq!(capped.files.len(), 5);
    assert!(capped.truncated);
    let below = repository.list_tree(&tree, Some(&rel("dir")), 1000).unwrap();
    assert_eq!(below.files.len(), 30);
    let single = repository.list_tree(&tree, Some(&rel("top.txt")), 1000).unwrap();
    assert_eq!(single.files.len(), 1);
    let none = repository.list_tree(&tree, Some(&rel("nothing")), 1000).unwrap();
    assert_eq!(none.files.len(), 0);
    let _ = TREE_MODE;
}

#[test]
fn an_object_whose_content_does_not_match_its_name_is_refused() {
    let fixture = Fixture::new();
    let id = fixture.blob(b"genuine");
    let hex = id.to_hex();
    let other = ObjectKindBytes::forged();
    std::fs::write(fixture.git_dir().join("objects").join(&hex[..2]).join(&hex[2..]), other)
        .unwrap();
    let repository = fixture.open();
    assert!(matches!(repository.read_object(&id), Err(GitError::CorruptObject { .. })));
}

struct ObjectKindBytes;

impl ObjectKindBytes {
    fn forged() -> Vec<u8> {
        use std::io::Write;
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(b"blob 6\0forged").unwrap();
        encoder.finish().unwrap()
    }
}

#[test]
fn unsupported_repository_formats_are_named() {
    for (config, feature) in [
        (
            "[core]\n\trepositoryformatversion = 1\n[extensions]\n\tobjectformat = sha256\n",
            "object format",
        ),
        (
            "[core]\n\trepositoryformatversion = 1\n[extensions]\n\trefstorage = reftable\n",
            "reference storage",
        ),
        ("[core]\n\trepositoryformatversion = 9\n", "newer than version 1"),
    ] {
        let fixture = Fixture::new();
        std::fs::write(fixture.git_dir().join("config"), config).unwrap();
        match Repository::open(fixture.path()) {
            Err(GitError::Unsupported { feature: found }) => {
                assert!(found.contains(feature), "{found}");
            }
            other => panic!("expected an unsupported repository, got {other:?}"),
        }
    }
}

#[test]
fn a_bare_directory_and_a_git_pointer_file_can_be_opened() {
    let fixture = Fixture::new();
    let ids = linear_history(&fixture);
    let bare = Repository::open(&fixture.git_dir()).unwrap();
    assert!(bare.info().work_tree.is_none());
    assert_eq!(bare.head_commit().unwrap(), Some(ids[2]));
    assert!(matches!(bare.status(&StatusOptions::default()), Err(GitError::BareRepository)));
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(
        outside.path().join(".git"),
        format!("gitdir: {}\n", fixture.git_dir().display()),
    )
    .unwrap();
    let pointed = Repository::open(outside.path()).unwrap();
    assert_eq!(pointed.head_commit().unwrap(), Some(ids[2]));
    std::fs::write(outside.path().join(".git"), "gitdir: \n").unwrap();
    assert!(Repository::open(outside.path()).is_err());
    std::fs::write(outside.path().join(".git"), "gitdir: /nonexistent/definitely/missing\n")
        .unwrap();
    assert!(matches!(Repository::open(outside.path()), Err(GitError::NotARepository { .. })));
}

#[test]
fn limits_apply_to_object_sizes() {
    let fixture = Fixture::new();
    let id = fixture.blob(&vec![b'a'; 4096]);
    let limits = GitLimits { max_object_bytes: 100, ..GitLimits::default() };
    let repository = Repository::open_with(fixture.path(), &limits).unwrap();
    assert!(repository.read_object(&id).is_err());
}

#[test]
fn reading_matches_real_git_on_loose_and_packed_histories() {
    let Some(mut real) = RealRepository::new() else {
        return;
    };
    let mut lines = String::new();
    let mut commits = Vec::new();
    for round in 0..12 {
        let _ = writeln!(lines, "line number {round} with some padding to make deltas worthwhile");
        real.write("big.txt", &lines);
        real.write(&format!("dir/file{round}.txt"), &format!("content {round}\n"));
        if round % 4 == 3 {
            real.write("dir/file0.txt", &format!("rewritten {round}\n"));
        }
        let who = ["Alice Liddell", "Bob Stone", "Carol Hale"][round % 3];
        commits.push(real.commit_all(who, &format!("round {round}")));
    }
    real.git(&["tag", "-a", "-m", "release", "v1", "HEAD~3"]);
    real.git(&["tag", "light", "HEAD~5"]);
    real.git(&["branch", "side", "HEAD~6"]);

    for packed in [false, true] {
        if packed {
            real.git(&["gc", "--aggressive", "--prune=now", "-q"]);
        }
        let repository = Repository::open(real.path()).unwrap();
        assert_eq!(repository.info().packs > 0, packed);
        let head = repository.resolve("HEAD").unwrap();
        assert_eq!(head.to_hex(), real.git(&["rev-parse", "HEAD"]).trim());
        for spec in [
            "HEAD~3",
            "main~2^{tree}",
            "v1",
            "v1^{commit}",
            "v1^{tree}",
            "light",
            "side",
            "HEAD:big.txt",
            "HEAD~4:dir/file0.txt",
        ] {
            let expected = real.git(&["rev-parse", spec]);
            assert_eq!(repository.resolve(spec).unwrap().to_hex(), expected.trim(), "{spec}");
        }
        let expected_log: Vec<String> =
            real.git(&["log", "--format=%H"]).lines().map(str::to_owned).collect();
        let mine =
            repository.log(&head, &LogOptions { max_count: 100, ..LogOptions::default() }).unwrap();
        let mine: Vec<String> = mine.entries.iter().map(|entry| entry.id.to_hex()).collect();
        assert_eq!(mine, expected_log);

        let expected_path: Vec<String> = real
            .git(&["log", "--format=%H", "--", "dir/file0.txt"])
            .lines()
            .map(str::to_owned)
            .collect();
        let mine = repository
            .log(
                &head,
                &LogOptions {
                    path: Some(rel("dir/file0.txt")),
                    max_count: 100,
                    ..LogOptions::default()
                },
            )
            .unwrap();
        let mine: Vec<String> = mine.entries.iter().map(|entry| entry.id.to_hex()).collect();
        assert_eq!(mine, expected_path);

        let blame = repository.blame(&head, &rel("big.txt"), &BlameOptions::default()).unwrap();
        let porcelain = real.git(&["blame", "--line-porcelain", "big.txt"]);
        let expected_commits: Vec<&str> = porcelain
            .lines()
            .filter(|line| {
                line.len() > 41
                    && line.as_bytes()[40] == b' '
                    && line[..40].bytes().all(|byte| byte.is_ascii_hexdigit())
            })
            .map(|line| &line[..40])
            .collect();
        let mine: Vec<String> =
            blame.lines.iter().map(|line| line.commit.unwrap().to_hex()).collect();
        assert_eq!(mine, expected_commits.iter().map(|hex| (*hex).to_owned()).collect::<Vec<_>>());
        assert!(blame.complete);

        let references = repository.references("refs/tags/").unwrap();
        let tag = references.iter().find(|reference| reference.name == "refs/tags/v1").unwrap();
        assert!(tag.peeled.is_some() || !packed);
        assert_eq!(repository.references("refs/heads/").unwrap().len(), 2);
    }
}

#[test]
fn worktree_state_matches_real_git_status() {
    let Some(mut real) = RealRepository::new() else {
        return;
    };
    real.write("kept.txt", "kept\n");
    real.write("edited.txt", "v1\n");
    real.write("removed.txt", "bye\n");
    real.write("staged-mod.txt", "a\n");
    real.write("mode.sh", "#!/bin/sh\n");
    real.commit_all("Alice Liddell", "base");
    real.write("edited.txt", "v2 changed\n");
    std::fs::remove_file(real.path().join("removed.txt")).unwrap();
    real.write("staged-mod.txt", "b\n");
    real.write("new-staged.txt", "n\n");
    real.git(&["add", "staged-mod.txt", "new-staged.txt"]);
    real.write("staged-mod.txt", "c\n");
    real.write("untracked.txt", "u\n");
    let repository = Repository::open(real.path()).unwrap();
    let status = repository.status(&StatusOptions::default()).unwrap();
    let expected = real.git(&["status", "--porcelain=v1", "--no-renames"]);
    let mut mine: Vec<String> = Vec::new();
    for entry in &status.staged {
        mine.push(format!("{}:{}", letter(entry.kind), entry.path));
    }
    for entry in &status.unstaged {
        mine.push(format!("_{}:{}", letter(entry.kind), entry.path));
    }
    mine.sort();
    let mut theirs: Vec<String> = Vec::new();
    for line in expected.lines().filter(|line| !line.starts_with("??")) {
        let (x, y, path) = (&line[0..1], &line[1..2], &line[3..]);
        if x != " " {
            theirs.push(format!("{x}:{path}"));
        }
        if y != " " {
            theirs.push(format!("_{y}:{path}"));
        }
    }
    theirs.sort();
    assert_eq!(mine, theirs);
    assert_eq!(status.branch.as_deref(), Some("refs/heads/main"));
    assert_eq!(status.conflicted.len(), 0);
}

fn letter(kind: StatusKind) -> &'static str {
    match kind {
        StatusKind::Added => "A",
        StatusKind::Modified => "M",
        StatusKind::Deleted => "D",
        StatusKind::TypeChanged => "T",
    }
}

#[test]
fn a_linked_worktree_shares_objects_and_references_with_its_main_repository() {
    let Some(mut real) = RealRepository::new() else {
        return;
    };
    real.write("a.txt", "a\n");
    let first = real.commit_all("Alice Liddell", "first");
    let holder = tempfile::tempdir().unwrap();
    let linked = holder.path().join("linked");
    real.git(&["worktree", "add", "-q", "-b", "feature", linked.to_str().unwrap()]);
    real.write("b.txt", "b\n");
    let second = real.commit_all("Bob Stone", "second on main");
    let repository = Repository::open(&linked).unwrap();
    assert!(repository.info().linked_worktree);
    assert_eq!(repository.resolve("main").unwrap().to_hex(), second);
    assert_eq!(repository.head_commit().unwrap().unwrap().to_hex(), first);
    match repository.head().unwrap() {
        Head::Branch { reference, .. } => assert_eq!(reference, "refs/heads/feature"),
        other @ Head::Detached { .. } => panic!("unexpected head {other:?}"),
    }
    assert_eq!(repository.status(&StatusOptions::default()).unwrap().staged.len(), 0);
}

#[test]
fn searching_a_revision_reads_blobs_without_a_working_tree() {
    use crate::search::{SearchOptions, SearchTruncation};
    let fixture = Fixture::new();
    let ids = linear_history(&fixture);
    let repository = fixture.open();
    let tree = repository.commit(&ids[2]).unwrap().tree;
    let outcome = repository.search_tree(&tree, "two", &SearchOptions::default()).unwrap();
    assert_eq!(outcome.matches.len(), 1);
    assert_eq!(outcome.matches[0].path.as_str(), "f.txt");
    assert_eq!(outcome.matches[0].line, 3);
    let old_tree = repository.commit(&ids[0]).unwrap().tree;
    let old = repository.search_tree(&old_tree, "two", &SearchOptions::default()).unwrap();
    assert_eq!(old.matches[0].text, "two");
    let capped = SearchOptions { max_files: 1, ..SearchOptions::default() };
    let outcome = repository.search_tree(&tree, "k", &capped).unwrap();
    assert_eq!(outcome.truncated, Some(SearchTruncation::Files));
}
