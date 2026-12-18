use std::fmt::Write as _;
use std::path::Path;

use super::apply::apply_with_failure;
use super::{
    ApplyAction, ApplyOptions, FileChange, FileContent, FileKind, LineOp, PatchError, PatchLimits,
    apply_patch, generate_patch, parse_patch,
};
use crate::path::RelativePath;
use crate::root::{WorkspaceRoot, WriteMode};

fn rel(text: &str) -> RelativePath {
    RelativePath::parse(text).unwrap()
}

fn workspace(files: &[(&str, &str)]) -> (tempfile::TempDir, WorkspaceRoot) {
    let directory = tempfile::tempdir().unwrap();
    let root = WorkspaceRoot::open(directory.path()).unwrap();
    for (path, content) in files {
        root.write_file(&rel(path), content.as_bytes(), false, WriteMode::CreateNew).unwrap();
    }
    (directory, root)
}

fn read(root: &WorkspaceRoot, path: &str) -> String {
    String::from_utf8(root.read_file(&rel(path), 1 << 20).unwrap()).unwrap()
}

fn parse(text: &str) -> Result<super::Patch, PatchError> {
    parse_patch(text.as_bytes(), &PatchLimits::default())
}

fn apply(root: &WorkspaceRoot, text: &str) -> Result<super::ApplyReport, PatchError> {
    apply_patch(&parse(text)?, root, &ApplyOptions::default())
}

const MODIFY: &str = "diff --git a/src/lib.rs b/src/lib.rs
index 1111111..2222222 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,4 +1,4 @@
 one
-two
+TWO
 three
 four
";

#[test]
fn a_modification_is_parsed_and_applied() {
    let patch = parse(MODIFY).unwrap();
    assert_eq!(patch.files.len(), 1);
    let file = &patch.files[0];
    assert_eq!(file.kind, FileKind::Modify);
    assert_eq!(file.new_path.as_ref().unwrap().as_str(), "src/lib.rs");
    assert_eq!(file.hunks[0].lines.iter().filter(|line| line.op == LineOp::Remove).count(), 1);
    let (_directory, root) = workspace(&[("src/lib.rs", "one\ntwo\nthree\nfour\n")]);
    let report = apply_patch(&patch, &root, &ApplyOptions::default()).unwrap();
    assert_eq!(read(&root, "src/lib.rs"), "one\nTWO\nthree\nfour\n");
    assert_eq!(report.files[0].action, ApplyAction::Modified);
    assert_eq!(report.files[0].offsets, vec![0]);
}

#[test]
fn creation_deletion_and_rename_with_edit() {
    let text = "diff --git a/new/dir/file.txt b/new/dir/file.txt
new file mode 100755
index 0000000..3333333
--- /dev/null
+++ b/new/dir/file.txt
@@ -0,0 +1,2 @@
+hello
+world
diff --git a/gone.txt b/gone.txt
deleted file mode 100644
index 4444444..0000000
--- a/gone.txt
+++ /dev/null
@@ -1 +0,0 @@
-bye
diff --git a/old.txt b/moved.txt
similarity index 66%
rename from old.txt
rename to moved.txt
index 5555555..6666666 100644
--- a/old.txt
+++ b/moved.txt
@@ -1,3 +1,3 @@
 a
-b
+B
 c
";
    let (directory, root) = workspace(&[("gone.txt", "bye\n"), ("old.txt", "a\nb\nc\n")]);
    let report = apply(&root, text).unwrap();
    assert_eq!(read(&root, "new/dir/file.txt"), "hello\nworld\n");
    assert!(root.metadata(&rel("gone.txt")).unwrap().is_none());
    assert!(root.metadata(&rel("old.txt")).unwrap().is_none());
    assert_eq!(read(&root, "moved.txt"), "a\nB\nc\n");
    assert!(root.metadata(&rel("new/dir/file.txt")).unwrap().unwrap().is_executable());
    assert_eq!(report.files.len(), 3);
    assert!(matches!(report.files[2].action, ApplyAction::Renamed { .. }));
    let reverse = ApplyOptions { reverse: true, ..ApplyOptions::default() };
    apply_patch(&parse(text).unwrap(), &root, &reverse).unwrap();
    assert_eq!(read(&root, "gone.txt"), "bye\n");
    assert_eq!(read(&root, "old.txt"), "a\nb\nc\n");
    assert!(root.metadata(&rel("moved.txt")).unwrap().is_none());
    assert!(!directory.path().join("new").exists());
}

#[test]
fn a_pure_rename_and_a_mode_change_have_no_hunks() {
    let text = "diff --git a/a.sh b/b.sh
similarity index 100%
rename from a.sh
rename to b.sh
diff --git a/tool b/tool
old mode 100644
new mode 100755
";
    let (_directory, root) = workspace(&[("a.sh", "echo\n"), ("tool", "x\n")]);
    apply(&root, text).unwrap();
    assert_eq!(read(&root, "b.sh"), "echo\n");
    assert!(root.metadata(&rel("tool")).unwrap().unwrap().is_executable());
}

#[test]
fn missing_newlines_at_the_end_of_a_file_are_preserved_and_checked() {
    let text = "diff --git a/f b/f
--- a/f
+++ b/f
@@ -1,2 +1,2 @@
 keep
-last
\\ No newline at end of file
+last\n\\ No newline at end of file
";
    let text = text.replace("+last\\n", "+last");
    let (_directory, root) = workspace(&[("f", "keep\nlast")]);
    apply(&root, &text).unwrap();
    assert_eq!(read(&root, "f"), "keep\nlast");
    let wrong = "diff --git a/f b/f
--- a/f
+++ b/f
@@ -1,2 +1,2 @@
 keep
-last
+LAST
";
    let (_other, root) = workspace(&[("f", "keep\nlast")]);
    assert!(matches!(apply(&root, wrong), Err(PatchError::Mismatch { .. })));
    assert_eq!(read(&root, "f"), "keep\nlast");
}

#[test]
fn quoted_paths_are_decoded_and_checked_like_any_other() {
    let text = "diff --git \"a/dir/with space\\303\\251.txt\" \"b/dir/with space\\303\\251.txt\"
--- \"a/dir/with space\\303\\251.txt\"
+++ \"b/dir/with space\\303\\251.txt\"
@@ -1 +1 @@
-x
+y
";
    let patch = parse(text).unwrap();
    assert_eq!(patch.files[0].new_path.as_ref().unwrap().as_str(), "dir/with spaceé.txt");
    let bad = "--- \"a/x\\000y\"\n+++ \"b/x\\000y\"\n@@ -1 +1 @@\n-x\n+y\n";
    assert!(matches!(parse(bad), Err(PatchError::BadPath { .. })));
    for broken in [
        "--- \"a/x\n+++ \"b/x\n",
        "--- \"a/x\\q\"\n+++ \"b/x\\q\"\n",
        "--- \"a/x\\4\"\n+++ \"b/x\\4\"\n",
    ] {
        assert!(parse(broken).is_err(), "{broken:?}");
    }
}

#[test]
fn a_preface_and_carriage_returns_in_headers_are_tolerated() {
    let text = "From: someone\nSubject: [PATCH] x\n\n---\n a | 2 +-\n\ndiff --git a/a b/a\r\n--- a/a\r\n+++ b/a\r\n@@ -1 +1 @@\r\n-x\r\n+y\r\n";
    let patch = parse(text).unwrap();
    assert_eq!(patch.files.len(), 1);
    assert_eq!(patch.files[0].hunks[0].lines[0].text, b"x\r");
}

#[test]
fn malformed_patches_are_rejected_with_a_line_and_a_reason() {
    let corpus = [
        "",
        "nothing here\n",
        "--- a/x\n",
        "--- a/x\n+++ b/x\n@@ -1 +1 @@\n",
        "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n",
        "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n+c\n",
        "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n?b\n",
        "--- a/x\n+++ b/x\n@@ -1,2 +1,1 @@\n-a\n+b\n",
        "--- a/x\n+++ b/x\n@@ -x +1 @@\n-a\n+b\n",
        "--- a/x\n+++ b/x\n@@ -1 +1\n-a\n+b\n",
        "--- a/x\n+++ b/x\n@@ -99999999999999999999 +1 @@\n-a\n+b\n",
        "--- a/x\n+++ b/x\n@@ -0,0 +0,0 @@\n",
        "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n@@ -1 +1 @@\n-a\n+b\n",
        "--- x\n+++ y\n@@ -1 +1 @@\n-a\n+b\n",
        "--- ax/y\n+++ bx/y\n@@ -1 +1 @@\n-a\n+b\n",
        "--- a/x\n+++ b/y\n@@ -1 +1 @@\n-a\n+b\n",
        "--- a/x\n@@ -1 +1 @@\n-a\n+b\n",
        "diff --git a/x b/x\nbogus header\n",
        "diff --git a/x b/x\nGIT binary patch\nliteral 0\n",
        "diff --git a/x b/x\nBinary files a/x and b/x differ\n",
        "diff --git a/x b/y\ncopy from x\ncopy to y\n",
        "diff --git a/x b/x\nnew file mode 120000\n--- /dev/null\n+++ b/x\n@@ -0,0 +1 @@\n+target\n",
        "diff --git a/x b/x\nnew file mode 160000\n",
        "diff --git a/x b/x\nold mode 100644\nnew mode 777777\n",
        "diff --git a/x b/y\nrename from x\n",
        "diff --git a/x b/x\nnew file mode 100644\n--- a/x\n+++ b/x\n@@ -0,0 +1 @@\n+a\n",
        "diff --git a/x b/x\n--- /dev/null\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n",
        "diff --git a/x b/x\n--- a/x\n+++ /dev/null\n@@ -1 +0,0 @@\n+oops\n",
        "diff --git x y\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n",
    ];
    for text in corpus {
        assert!(parse(text).is_err(), "must be rejected: {text:?}");
    }
}

#[test]
fn traversal_and_protected_paths_never_survive_parsing() {
    let hostile = [
        "../escape",
        "a/../../escape",
        "/etc/cron.d/job",
        ".git/config",
        ".git/hooks/pre-commit",
        ".GIT/hooks/post-checkout",
        ".git /config",
        "dir/.git/config",
        "GIT~1/config",
        ".g\u{200b}it/config",
        "a//b",
        "a/./b",
        "a/b/",
        "back\\slash",
        "nul\0byte",
        "tab\tname",
        "C:\\Windows\\system32",
        "..",
        ".",
    ];
    for path in hostile {
        let quoted = path.replace('\\', "\\\\").replace('\0', "\\000").replace('\t', "\\t");
        let text = format!(
            "diff --git \"a/{quoted}\" \"b/{quoted}\"\n--- \"a/{quoted}\"\n+++ \"b/{quoted}\"\n@@ -1 +1 @@\n-a\n+b\n"
        );
        assert!(
            matches!(parse(&text), Err(PatchError::BadPath { .. })),
            "path {path:?} must be refused"
        );
        if path.contains('\t') {
            continue;
        }
        let plain = format!("--- a/{path}\n+++ b/{path}\n@@ -1 +1 @@\n-a\n+b\n");
        assert!(parse(&plain).is_err(), "plain path {path:?} must be refused");
    }
    let rename = "diff --git a/x b/y\nrename from x\nrename to ../../y\n";
    assert!(matches!(parse(rename), Err(PatchError::BadPath { .. })));
}

#[test]
fn limits_apply_to_every_dimension() {
    let tight = |limits: PatchLimits| parse_patch(MODIFY.as_bytes(), &limits);
    assert!(matches!(
        tight(PatchLimits { max_patch_bytes: 10, ..PatchLimits::default() }),
        Err(PatchError::LimitExceeded { .. })
    ));
    assert!(matches!(
        tight(PatchLimits { max_total_lines: 2, ..PatchLimits::default() }),
        Err(PatchError::LimitExceeded { .. })
    ));
    assert!(matches!(
        tight(PatchLimits { max_line_bytes: 2, ..PatchLimits::default() }),
        Err(PatchError::LimitExceeded { .. })
    ));
    let many = MODIFY.repeat(3);
    assert!(matches!(
        parse_patch(many.as_bytes(), &PatchLimits { max_files: 2, ..PatchLimits::default() }),
        Err(PatchError::LimitExceeded { .. })
    ));
    let mut hunks = String::from("--- a/x\n+++ b/x\n");
    for number in 0..10 {
        let _ = write!(hunks, "@@ -{} +{} @@\n-a\n+b\n", number * 2 + 1, number * 2 + 1);
    }
    assert!(matches!(
        parse_patch(
            hunks.as_bytes(),
            &PatchLimits { max_hunks_per_file: 5, ..PatchLimits::default() }
        ),
        Err(PatchError::LimitExceeded { .. })
    ));
}

#[test]
fn a_failed_hunk_changes_nothing_in_any_file() {
    let text = "diff --git a/one b/one
--- a/one
+++ b/one
@@ -1 +1 @@
-a
+A
diff --git a/two b/two
--- a/two
+++ b/two
@@ -1 +1 @@
-nope
+B
";
    let (_directory, root) = workspace(&[("one", "a\n"), ("two", "b\n")]);
    match apply(&root, text) {
        Err(PatchError::Mismatch { path, hunk, .. }) => {
            assert_eq!(path, "two");
            assert_eq!(hunk, 1);
        }
        other => panic!("expected a mismatch, got {other:?}"),
    }
    assert_eq!(read(&root, "one"), "a\n");
}

#[test]
fn a_dry_run_reports_without_touching_the_workspace() {
    let (_directory, root) = workspace(&[("src/lib.rs", "one\ntwo\nthree\nfour\n")]);
    let options = ApplyOptions { dry_run: true, ..ApplyOptions::default() };
    let report = apply_patch(&parse(MODIFY).unwrap(), &root, &options).unwrap();
    assert!(report.dry_run);
    assert_eq!(report.files.len(), 1);
    assert_eq!(read(&root, "src/lib.rs"), "one\ntwo\nthree\nfour\n");
}

#[test]
fn a_shifted_hunk_applies_only_within_the_allowed_offset() {
    let shifted = "line0\nline1\none\ntwo\nthree\nfour\n";
    let (_directory, root) = workspace(&[("src/lib.rs", shifted)]);
    assert!(matches!(apply(&root, MODIFY), Err(PatchError::Mismatch { .. })));
    let options = ApplyOptions { max_offset: 5, ..ApplyOptions::default() };
    let report = apply_patch(&parse(MODIFY).unwrap(), &root, &options).unwrap();
    assert_eq!(report.files[0].offsets, vec![2]);
    assert_eq!(read(&root, "src/lib.rs"), "line0\nline1\none\nTWO\nthree\nfour\n");
}

#[test]
fn preconditions_on_the_target_are_enforced() {
    let create =
        "diff --git a/x b/x\nnew file mode 100644\n--- /dev/null\n+++ b/x\n@@ -0,0 +1 @@\n+a\n";
    let (_directory, root) = workspace(&[("x", "already\n")]);
    assert!(matches!(apply(&root, create), Err(PatchError::Exists { .. })));
    let modify = "--- a/missing\n+++ b/missing\n@@ -1 +1 @@\n-a\n+b\n";
    assert!(matches!(apply(&root, modify), Err(PatchError::Missing { .. })));
    let partial_delete = "diff --git a/x b/x\ndeleted file mode 100644\n--- a/x\n+++ /dev/null\n@@ -1 +0,0 @@\n-already\n";
    let (_other, root) = workspace(&[("x", "already\nmore\n")]);
    assert!(matches!(apply(&root, partial_delete), Err(PatchError::Mismatch { .. })));
    assert_eq!(read(&root, "x"), "already\nmore\n");
    let onto_existing = "diff --git a/a b/b\nrename from a\nrename to b\n";
    let (_third, root) = workspace(&[("a", "1\n"), ("b", "2\n")]);
    assert!(matches!(apply(&root, onto_existing), Err(PatchError::Exists { .. })));
}

#[test]
fn two_spellings_of_the_same_path_in_one_patch_are_refused() {
    let text = "--- a/File.txt\n+++ b/File.txt\n@@ -1 +1 @@\n-a\n+b\n--- a/file.txt\n+++ b/file.txt\n@@ -1 +1 @@\n-a\n+b\n";
    let (_directory, root) = workspace(&[("File.txt", "a\n"), ("file.txt", "a\n")]);
    assert!(matches!(apply(&root, text), Err(PatchError::DuplicatePath { .. })));
    let accents = "--- a/caf\u{e9}\n+++ b/caf\u{e9}\n@@ -1 +1 @@\n-a\n+b\n--- a/cafe\u{301}\n+++ b/cafe\u{301}\n@@ -1 +1 @@\n-a\n+b\n";
    assert!(matches!(apply(&root, accents), Err(PatchError::DuplicatePath { .. })));
}

#[test]
fn symbolic_links_directories_and_special_targets_are_refused() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), "secret\n").unwrap();
    let directory = tempfile::tempdir().unwrap();
    let root = WorkspaceRoot::open(directory.path()).unwrap();
    std::os::unix::fs::symlink(outside.path(), directory.path().join("linked")).unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("secret.txt"),
        directory.path().join("file-link"),
    )
    .unwrap();
    std::fs::create_dir(directory.path().join("plain-dir")).unwrap();
    let create_through_link = "--- /dev/null\n+++ b/linked/planted.txt\n@@ -0,0 +1 @@\n+owned\n";
    assert!(apply(&root, create_through_link).is_err());
    assert!(!outside.path().join("planted.txt").exists());
    let modify_link = "--- a/file-link\n+++ b/file-link\n@@ -1 +1 @@\n-secret\n+owned\n";
    assert!(matches!(apply(&root, modify_link), Err(PatchError::NotRegular { .. })));
    assert_eq!(std::fs::read_to_string(outside.path().join("secret.txt")).unwrap(), "secret\n");
    let modify_dir = "--- a/plain-dir\n+++ b/plain-dir\n@@ -1 +1 @@\n-a\n+b\n";
    assert!(matches!(apply(&root, modify_dir), Err(PatchError::NotRegular { .. })));
    let delete_through_link = "diff --git a/linked/secret.txt b/linked/secret.txt\ndeleted file mode 100644\n--- a/linked/secret.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-secret\n";
    assert!(apply(&root, delete_through_link).is_err());
    assert!(outside.path().join("secret.txt").exists());
    let create_over_link = "--- /dev/null\n+++ b/file-link\n@@ -0,0 +1 @@\n+owned\n";
    assert!(matches!(apply(&root, create_over_link), Err(PatchError::Exists { .. })));
}

#[test]
fn a_hard_link_is_replaced_not_written_through() {
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("shared.txt");
    std::fs::write(&target, "one\n").unwrap();
    let directory = tempfile::tempdir().unwrap();
    std::fs::hard_link(&target, directory.path().join("alias.txt")).unwrap();
    let root = WorkspaceRoot::open(directory.path()).unwrap();
    apply(&root, "--- a/alias.txt\n+++ b/alias.txt\n@@ -1 +1 @@\n-one\n+two\n").unwrap();
    assert_eq!(read(&root, "alias.txt"), "two\n");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "one\n");
}

#[test]
fn a_failure_in_the_middle_is_rolled_back() {
    let text = "diff --git a/a b/a
--- a/a
+++ b/a
@@ -1 +1 @@
-a
+A
diff --git a/dir/new b/dir/new
new file mode 100644
--- /dev/null
+++ b/dir/new
@@ -0,0 +1 @@
+n
diff --git a/c b/c
deleted file mode 100644
--- a/c
+++ /dev/null
@@ -1 +0,0 @@
-c
";
    for fail_at in 0..3 {
        let (directory, root) = workspace(&[("a", "a\n"), ("c", "c\n")]);
        let patch = parse(text).unwrap();
        let error =
            apply_with_failure(&patch, &root, &ApplyOptions::default(), fail_at).unwrap_err();
        assert!(matches!(error, PatchError::Root(_)), "{error:?}");
        assert_eq!(read(&root, "a"), "a\n", "step {fail_at}");
        assert_eq!(read(&root, "c"), "c\n", "step {fail_at}");
        assert!(!directory.path().join("dir").exists(), "step {fail_at}");
    }
}

#[test]
fn the_size_of_a_result_is_bounded() {
    let text = "--- /dev/null\n+++ b/big\n@@ -0,0 +1,3 @@\n+aaaaaaaaaa\n+aaaaaaaaaa\n+aaaaaaaaaa\n";
    let (_directory, root) = workspace(&[]);
    let options = ApplyOptions {
        limits: PatchLimits { max_file_bytes: 20, ..PatchLimits::default() },
        ..ApplyOptions::default()
    };
    assert!(matches!(
        apply_patch(&parse(text).unwrap(), &root, &options),
        Err(PatchError::LimitExceeded { .. })
    ));
    let total = ApplyOptions {
        limits: PatchLimits { max_total_bytes: 20, ..PatchLimits::default() },
        ..ApplyOptions::default()
    };
    assert!(matches!(
        apply_patch(&parse(text).unwrap(), &root, &total),
        Err(PatchError::LimitExceeded { .. })
    ));
}

struct Xorshift(u64);

impl Xorshift {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % bound as u64).unwrap()
    }
}

fn random_file(random: &mut Xorshift) -> Vec<u8> {
    let count = random.below(25);
    let mut content = Vec::new();
    for _ in 0..count {
        let width = random.below(4);
        for _ in 0..width {
            content.push(b"abc de"[random.below(6)]);
        }
        content.push(b'\n');
    }
    if random.below(4) == 0 && !content.is_empty() {
        content.pop();
    }
    content
}

fn mutate(random: &mut Xorshift, original: &[u8]) -> Vec<u8> {
    let mut lines: Vec<Vec<u8>> =
        original.split(|byte| *byte == b'\n').map(<[u8]>::to_vec).collect();
    let trailing_newline = original.last() == Some(&b'\n');
    if trailing_newline {
        lines.pop();
    }
    for _ in 0..=random.below(4) {
        match random.below(3) {
            0 if !lines.is_empty() => {
                let index = random.below(lines.len());
                lines.remove(index);
            }
            1 => {
                let index = random.below(lines.len() + 1);
                lines.insert(index, format!("new{}", random.below(100)).into_bytes());
            }
            _ if !lines.is_empty() => {
                let index = random.below(lines.len());
                lines[index] = format!("edit{}", random.below(100)).into_bytes();
            }
            _ => {}
        }
    }
    let mut content = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        content.extend_from_slice(line);
        if index + 1 < lines.len() || trailing_newline || random.below(3) != 0 {
            content.push(b'\n');
        }
    }
    content
}

#[test]
fn generated_patches_round_trip_through_parse_apply_and_reverse() {
    let mut random = Xorshift(0x2545_f491_4f6c_dd1d);
    for round in 0..400 {
        let old = random_file(&mut random);
        let new = mutate(&mut random, &old);
        let context = random.below(5);
        let change = FileChange {
            path: rel("f.txt"),
            old: Some(FileContent { bytes: old.clone(), executable: false }),
            new: Some(FileContent { bytes: new.clone(), executable: false }),
        };
        let text = generate_patch(&[change], context, &PatchLimits::default()).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let root = WorkspaceRoot::open(directory.path()).unwrap();
        root.write_file(&rel("f.txt"), &old, false, WriteMode::CreateNew).unwrap();
        if text.is_empty() {
            assert_eq!(old, new, "round {round}");
            continue;
        }
        let patch = parse_patch(&text, &PatchLimits::default()).unwrap_or_else(|error| {
            panic!("round {round}: {error}\n{}", String::from_utf8_lossy(&text))
        });
        apply_patch(&patch, &root, &ApplyOptions::default()).unwrap_or_else(|error| {
            panic!("round {round}: {error}\n{}", String::from_utf8_lossy(&text))
        });
        assert_eq!(root.read_file(&rel("f.txt"), 1 << 20).unwrap(), new, "round {round}");
        let reverse = ApplyOptions { reverse: true, ..ApplyOptions::default() };
        apply_patch(&patch, &root, &reverse).unwrap();
        assert_eq!(root.read_file(&rel("f.txt"), 1 << 20).unwrap(), old, "round {round}");
    }
}

#[test]
fn generated_creations_deletions_and_mode_changes_round_trip() {
    let content =
        |text: &str, executable| Some(FileContent { bytes: text.as_bytes().to_vec(), executable });
    let changes = vec![
        FileChange { path: rel("created/new.txt"), old: None, new: content("fresh\n", true) },
        FileChange { path: rel("removed.txt"), old: content("old\n", false), new: None },
        FileChange { path: rel("mode.sh"), old: content("x\n", false), new: content("x\n", true) },
        FileChange { path: rel("empty-new"), old: None, new: content("", false) },
        FileChange {
            path: rel("same.txt"),
            old: content("s\n", false),
            new: content("s\n", false),
        },
    ];
    let text = generate_patch(&changes, 3, &PatchLimits::default()).unwrap();
    let patch = parse_patch(&text, &PatchLimits::default()).unwrap();
    assert_eq!(patch.files.len(), 4);
    let (_directory, root) =
        workspace(&[("removed.txt", "old\n"), ("mode.sh", "x\n"), ("same.txt", "s\n")]);
    apply_patch(&patch, &root, &ApplyOptions::default()).unwrap();
    assert_eq!(read(&root, "created/new.txt"), "fresh\n");
    assert!(root.metadata(&rel("created/new.txt")).unwrap().unwrap().is_executable());
    assert!(root.metadata(&rel("removed.txt")).unwrap().is_none());
    assert!(root.metadata(&rel("mode.sh")).unwrap().unwrap().is_executable());
    assert_eq!(read(&root, "empty-new"), "");
    apply_patch(&patch, &root, &ApplyOptions { reverse: true, ..ApplyOptions::default() }).unwrap();
    assert!(root.metadata(&rel("created")).unwrap().is_none());
    assert_eq!(read(&root, "removed.txt"), "old\n");
    assert!(!root.metadata(&rel("mode.sh")).unwrap().unwrap().is_executable());
}

#[test]
fn binary_and_oversized_content_cannot_be_turned_into_a_patch() {
    let binary = FileChange {
        path: rel("b"),
        old: None,
        new: Some(FileContent { bytes: vec![0, 1, 2], executable: false }),
    };
    assert!(matches!(
        generate_patch(&[binary], 3, &PatchLimits::default()),
        Err(PatchError::Binary { .. })
    ));
    let large = FileChange {
        path: rel("l"),
        old: None,
        new: Some(FileContent { bytes: vec![b'a'; 100], executable: false }),
    };
    let limits = PatchLimits { max_file_bytes: 10, ..PatchLimits::default() };
    assert!(matches!(generate_patch(&[large], 3, &limits), Err(PatchError::LimitExceeded { .. })));
}

#[test]
fn damaged_patches_never_panic_and_never_write_outside_the_workspace() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("sentinel"), "intact").unwrap();
    let seeds = [MODIFY.as_bytes().to_vec(), {
        let mut text = Vec::new();
        text.extend_from_slice(b"diff --git a/new/x b/new/x\nnew file mode 100644\n--- /dev/null\n+++ b/new/x\n@@ -0,0 +1 @@\n+a\n");
        text
    }];
    let mut random = Xorshift(0x9e37_79b9_7f4a_7c15);
    let alphabet: Vec<u8> = b"\n\t\r\0\"\\/.@+- abgitdevnull0123456789,~".to_vec();
    for round in 0..3000 {
        let mut text = seeds[round % seeds.len()].clone();
        for _ in 0..=random.below(6) {
            if text.is_empty() {
                break;
            }
            let position = random.below(text.len());
            match random.below(4) {
                0 => text[position] = alphabet[random.below(alphabet.len())],
                1 => {
                    text.remove(position);
                }
                2 => text.insert(position, alphabet[random.below(alphabet.len())]),
                _ => text.truncate(position.max(1)),
            }
        }
        let Ok(patch) = parse_patch(&text, &PatchLimits::default()) else {
            continue;
        };
        for path in patch.touched_paths() {
            assert!(!path.as_str().starts_with('/'));
            assert!(path.components().all(|component| component != ".." && component != "."));
        }
        let directory = tempfile::tempdir().unwrap();
        let root = WorkspaceRoot::open(directory.path()).unwrap();
        root.write_file(
            &rel("src/lib.rs"),
            b"one\ntwo\nthree\nfour\n",
            false,
            WriteMode::CreateNew,
        )
        .unwrap();
        let options = ApplyOptions { max_offset: 3, ..ApplyOptions::default() };
        let _ = apply_patch(&patch, &root, &options);
        assert_eq!(std::fs::read_to_string(outside.path().join("sentinel")).unwrap(), "intact");
        assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 1);
    }
}

#[test]
fn a_directory_swapped_for_a_link_while_patches_apply_never_leaks_a_write() {
    let outside = tempfile::tempdir().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let root = WorkspaceRoot::open(directory.path()).unwrap();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flipper = {
        let stop = std::sync::Arc::clone(&stop);
        let base = directory.path().to_path_buf();
        let target = outside.path().to_path_buf();
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = std::fs::remove_dir_all(base.join("swap"));
                let _ = std::fs::create_dir(base.join("swap"));
                let _ = std::fs::remove_dir_all(base.join("swap"));
                let _ = std::os::unix::fs::symlink(&target, base.join("swap"));
                let _ = std::fs::remove_file(base.join("swap"));
            }
        })
    };
    let text = "--- /dev/null\n+++ b/swap/inner/file.txt\n@@ -0,0 +1 @@\n+payload\n";
    let patch = parse(text).unwrap();
    for _ in 0..1500 {
        let _ = apply_patch(&patch, &root, &ApplyOptions::default());
        let _ = std::fs::remove_dir_all(directory.path().join("swap"));
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    flipper.join().unwrap();
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
}

fn have_git() -> bool {
    std::process::Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

fn git_apply_check(directory: &Path, patch: &[u8]) -> bool {
    use std::io::Write;
    let mut child = std::process::Command::new("git")
        .args(["apply", "--check", "-"])
        .current_dir(directory)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", directory)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(patch).unwrap();
    child.wait().unwrap().success()
}

#[test]
fn generated_patches_are_accepted_by_git_apply() {
    if !have_git() {
        eprintln!("skipped: the git executable is not available on this host");
        return;
    }
    let mut random = Xorshift(0x0123_4567_89ab_cdef);
    for round in 0..40 {
        let old = random_file(&mut random);
        let new = mutate(&mut random, &old);
        let change = FileChange {
            path: rel("dir/f.txt"),
            old: Some(FileContent { bytes: old.clone(), executable: false }),
            new: Some(FileContent { bytes: new, executable: false }),
        };
        let text = generate_patch(&[change], 3, &PatchLimits::default()).unwrap();
        if text.is_empty() {
            continue;
        }
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir(directory.path().join("dir")).unwrap();
        std::fs::write(directory.path().join("dir/f.txt"), &old).unwrap();
        assert!(
            git_apply_check(directory.path(), &text),
            "round {round}\n{}",
            String::from_utf8_lossy(&text)
        );
    }
}

#[test]
fn patches_written_by_git_diff_are_understood() {
    if !have_git() {
        eprintln!("skipped: the git executable is not available on this host");
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(directory.path())
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("HOME", directory.path())
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        output.stdout
    };
    run(&["init", "-q"]);
    let root = WorkspaceRoot::open(directory.path()).unwrap();
    for (path, content) in [
        ("a.txt", "1\n2\n3\n"),
        ("gone.txt", "g\n"),
        ("old name.txt", "same\ncontent\nhere\n"),
        ("sp\u{e9}cial.txt", "x\n"),
    ] {
        root.write_file(&rel(path), content.as_bytes(), false, WriteMode::CreateNew).unwrap();
    }
    run(&["add", "-A"]);
    run(&["-c", "user.name=T", "-c", "user.email=t@example.com", "commit", "-q", "-m", "base"]);
    let before: Vec<(String, Vec<u8>)> = ["a.txt", "gone.txt", "old name.txt", "sp\u{e9}cial.txt"]
        .iter()
        .map(|path| ((*path).to_owned(), root.read_file(&rel(path), 1 << 20).unwrap()))
        .collect();
    root.write_file(&rel("a.txt"), b"1\ntwo\n3\n4\n", false, WriteMode::Replace).unwrap();
    root.remove_file(&rel("gone.txt")).unwrap();
    root.remove_file(&rel("old name.txt")).unwrap();
    root.write_file(
        &rel("renamed name.txt"),
        b"same\ncontent\nhere\n",
        false,
        WriteMode::CreateNew,
    )
    .unwrap();
    root.write_file(&rel("sp\u{e9}cial.txt"), b"y\n", false, WriteMode::Replace).unwrap();
    root.write_file(&rel("brand/new.sh"), b"#!/bin/sh\n", true, WriteMode::CreateNew).unwrap();
    run(&["add", "-A"]);
    let diff = run(&["diff", "--cached", "-M"]);
    let patch = parse_patch(&diff, &PatchLimits::default()).unwrap();
    assert!(patch.files.iter().any(|file| file.kind == FileKind::Rename));
    assert!(patch.files.iter().any(|file| file.kind == FileKind::Create));
    assert!(patch.files.iter().any(|file| file.kind == FileKind::Delete));
    let after_files: Vec<String> =
        ["a.txt", "renamed name.txt", "sp\u{e9}cial.txt", "brand/new.sh"]
            .iter()
            .map(|path| String::from_utf8(root.read_file(&rel(path), 1 << 20).unwrap()).unwrap())
            .collect();
    let reset = tempfile::tempdir().unwrap();
    let fresh = WorkspaceRoot::open(reset.path()).unwrap();
    for (path, content) in &before {
        fresh.write_file(&rel(path), content, false, WriteMode::CreateNew).unwrap();
    }
    apply_patch(&patch, &fresh, &ApplyOptions::default()).unwrap();
    for (path, expected) in
        ["a.txt", "renamed name.txt", "sp\u{e9}cial.txt", "brand/new.sh"].iter().zip(after_files)
    {
        assert_eq!(read(&fresh, path), expected, "{path}");
    }
    assert!(fresh.metadata(&rel("gone.txt")).unwrap().is_none());
    assert!(fresh.metadata(&rel("old name.txt")).unwrap().is_none());
    assert!(fresh.metadata(&rel("brand/new.sh")).unwrap().unwrap().is_executable());
}
