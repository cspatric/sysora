use std::sync::Arc;

use serde_json::{Value, json};
use sysora_code::{
    ApplyOptions, PatchLimits, RelativePath, WorkspaceRoot, WriteMode, apply_patch, parse_patch,
};
use sysora_tool::{
    CancelToken, Capability, Execution, Handle, ManualClock, Scope, Tool, ToolError,
};

use super::{Blame, DiffShow, Outline, PatchApply, ReadFile, Search, Symbols, TestsList, TestsRun};
use crate::copy::CopyLimits;
use crate::gitwrite::{GitStore, Identity};
use crate::review::ReviewOptions;
use crate::role::{Permissions, Role};
use crate::testkit::{
    Fixture, RuleExecutor, fixture, fixture_in, fixture_with, handle_for, invoke,
};
use crate::tools::{registry, split_chunks};

const FILES: &[(&str, &str)] = &[
    (
        "src/lib.rs",
        "pub fn value() -> &'static str {\n    \"bad\"\n}\n\npub fn other() -> u32 {\n    3\n}\n",
    ),
    ("src/value.txt", "bad\n"),
    ("README.md", "# demo\n"),
    ("tests/check.rs", "#[test]\nfn checks_the_value() {\n    assert_eq!(1, 1);\n}\n"),
    ("Cargo.toml", "[package]\nname = \"demo\"\n"),
];

const FIX: &str = "--- a/src/value.txt\n+++ b/src/value.txt\n@@ -1 +1 @@\n-bad\n+good\n";

fn rel(text: &str) -> RelativePath {
    RelativePath::parse(text).unwrap()
}

fn demo() -> Fixture {
    fixture(FILES, Arc::new(RuleExecutor::reading("src/value.txt", "good\n")), 2)
}

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap().to_owned()
}

fn denied(result: Result<sysora_tool::ToolOutput, ToolError>) -> String {
    match result {
        Err(ToolError::Denied(message)) => message,
        other => panic!("expected a denial, got {other:?}"),
    }
}

fn invalid(result: Result<sysora_tool::ToolOutput, ToolError>) -> String {
    match result {
        Err(ToolError::Invalid(message)) => message,
        other => panic!("expected an invalid request, got {other:?}"),
    }
}

#[test]
fn the_registry_holds_the_nine_typed_tools() {
    let fixture = demo();
    let registry = registry(&fixture.shared).unwrap();
    assert_eq!(registry.len(), 9);
    let names = registry.names();
    for name in crate::role::TOOLS {
        assert!(names.iter().any(|found| found == name), "{name}");
    }
}

#[test]
fn read_file_pages_through_the_edited_copy_and_redacts_secrets() {
    let fixture = demo();
    let tool = ReadFile::new(Arc::clone(&fixture.shared));
    let handle = handle_for(&Role::coder());
    let whole = invoke(&tool, &handle, &json!({"path": "src/lib.rs"})).unwrap();
    assert_eq!(whole.value["total_lines"], 7);
    assert_eq!(whole.value["truncated"], false);
    assert!(text(&whole.value, "text").starts_with("pub fn value()"));
    assert_eq!(whole.evidence.len(), 1);
    let part =
        invoke(&tool, &handle, &json!({"path": "src/lib.rs", "start_line": 5, "end_line": 6}))
            .unwrap();
    assert_eq!(text(&part.value, "text"), "pub fn other() -> u32 {\n    3\n");
    assert_eq!(part.value["start_line"], 5);
    assert_eq!(part.value["end_line"], 6);
    assert_eq!(part.value["truncated"], true);
    invalid(invoke(&tool, &handle, &json!({"path": "src/lib.rs", "start_line": 99})));
    let token = format!("{}{}", "ghp_", "0123456789abcdefghijklmnopqrstuvwxyz");
    fixture
        .shared
        .workspace
        .tree()
        .write_file(
            &rel("notes.txt"),
            format!("token = {token}\n").as_bytes(),
            false,
            WriteMode::CreateNew,
        )
        .unwrap();
    let notes = invoke(&tool, &handle, &json!({"path": "notes.txt"})).unwrap();
    assert!(!text(&notes.value, "text").contains(&token));
}

#[test]
fn read_file_refuses_unsafe_paths_binary_files_and_paths_outside_the_grant() {
    let fixture = demo();
    let tool = ReadFile::new(Arc::clone(&fixture.shared));
    let handle = handle_for(&Role::coder());
    for path in ["../etc/passwd", "/etc/passwd", ".git/config", "src/../../x", ""] {
        let result = invoke(&tool, &handle, &json!({ "path": path }));
        assert!(matches!(result, Err(ToolError::Invalid(_))), "{path}: {result:?}");
    }
    fixture
        .shared
        .workspace
        .tree()
        .write_file(&rel("blob.bin"), &[0, 1, 2, 3], false, WriteMode::CreateNew)
        .unwrap();
    assert!(invalid(invoke(&tool, &handle, &json!({"path": "blob.bin"}))).contains("binary"));
    assert!(matches!(
        invoke(&tool, &handle, &json!({"path": "missing.rs"})),
        Err(ToolError::NotFound(_))
    ));
    let narrow = Handle::granting(
        "c",
        vec![Capability::new("repo.read", Scope::path_prefix("/src"))],
        CancelToken::new(),
    );
    assert!(invoke(&tool, &narrow, &json!({"path": "src/lib.rs"})).is_ok());
    denied(invoke(&tool, &narrow, &json!({"path": "README.md"})));
}

#[test]
fn search_symbols_and_outline_look_at_the_edited_copy() {
    let fixture = demo();
    let handle = handle_for(&Role::coder());
    let search = Search::new(Arc::clone(&fixture.shared));
    let found = invoke(&search, &handle, &json!({"query": "fn other"})).unwrap();
    assert_eq!(found.evidence.len(), 1);
    assert_eq!(found.evidence[0].id, "src/lib.rs");
    assert_eq!(found.value["matches"][0]["path"], "src/lib.rs");
    assert_eq!(found.value["matches"][0]["line"], 5);
    let nothing = invoke(&search, &handle, &json!({"query": "no such text"})).unwrap();
    assert_eq!(nothing.value["matches"].as_array().unwrap().len(), 0);
    invalid(invoke(&search, &handle, &json!({"query": ""})));
    invalid(invoke(&search, &handle, &json!({"query": "(", "regex": true})));
    let symbols = Symbols::new(Arc::clone(&fixture.shared));
    let named = invoke(&symbols, &handle, &json!({"name": "other"})).unwrap();
    assert_eq!(named.value["symbols"][0]["name"], "other");
    assert_eq!(named.value["symbols"][0]["path"], "src/lib.rs");
    let outline = Outline::new(Arc::clone(&fixture.shared));
    let listed = invoke(&outline, &handle, &json!({"path": "src/lib.rs"})).unwrap();
    assert_eq!(listed.value["language"], "rust");
    assert_eq!(listed.value["symbols"].as_array().unwrap().len(), 2);
    fixture
        .shared
        .workspace
        .tree()
        .write_file(&rel("src/more.rs"), b"pub fn added_later() {}\n", false, WriteMode::CreateNew)
        .unwrap();
    let later = invoke(&symbols, &handle, &json!({"name": "added_later"})).unwrap();
    assert_eq!(later.value["symbols"].as_array().unwrap().len(), 1);
}

#[test]
fn blame_needs_a_repository_with_history() {
    let plain = demo();
    let tool = Blame::new(Arc::clone(&plain.shared));
    let handle = handle_for(&Role::coder());
    let arguments = json!({"path": "src/value.txt", "start_line": 1, "end_line": 1});
    assert!(matches!(invoke(&tool, &handle, &arguments), Err(ToolError::Unavailable(_))));

    let original = tempfile::tempdir().unwrap();
    let root = WorkspaceRoot::open(original.path()).unwrap();
    root.write_file(&rel("src/value.txt"), b"bad\n", false, WriteMode::CreateNew).unwrap();
    let store = GitStore::init(original.path(), "main").unwrap();
    let limits = CopyLimits::default();
    let first_tree = store.snapshot(&root, &limits).unwrap();
    let first = store
        .commit(&first_tree, &[], &Identity::placeholder(), 1_700_000_000, "introduce the value")
        .unwrap();
    root.write_file(&rel("src/value.txt"), b"bad\nmore\n", false, WriteMode::Replace).unwrap();
    let second_tree = store.snapshot(&root, &limits).unwrap();
    let second = store
        .commit(&second_tree, &[first], &Identity::placeholder(), 1_700_000_100, "add a line")
        .unwrap();
    store.set_branch("main", &second).unwrap();
    let history = fixture_in(
        original,
        Arc::new(RuleExecutor::reading("src/value.txt", "bad\n")),
        1,
        ReviewOptions::default(),
    );
    let tool = Blame::new(Arc::clone(&history.shared));
    let output =
        invoke(&tool, &handle, &json!({"path": "src/value.txt", "start_line": 1, "end_line": 2}))
            .unwrap();
    let lines = output.value["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["summary"], "introduce the value");
    assert_eq!(lines[1]["summary"], "add a line");
    invalid(invoke(
        &tool,
        &handle,
        &json!({"path": "src/value.txt", "start_line": 1, "end_line": 900}),
    ));
}

#[test]
fn tests_run_uses_a_fresh_copy_of_the_edits_and_counts_its_runs() {
    let fixture = demo();
    let handle = handle_for(&Role::coder());
    let list = TestsList::new(Arc::clone(&fixture.shared));
    let listed = invoke(&list, &handle, &json!({})).unwrap();
    assert_eq!(listed.value["commands"][0]["id"], "t1");
    assert_eq!(listed.value["runs_left"], 2);
    let run = TestsRun::new(Arc::clone(&fixture.shared));
    let first = invoke(&run, &handle, &json!({"test_id": "t1"})).unwrap();
    assert_eq!(first.value["status"], "failed");
    assert_eq!(first.value["failing"][0], "suite::checks_the_value");
    assert_eq!(first.value["run"], 1);
    assert_eq!(first.evidence[0].kind, "run");
    assert_eq!(first.evidence[0].id, "1");
    let apply = PatchApply::new(Arc::clone(&fixture.shared));
    invoke(&apply, &handle, &json!({ "patch": FIX })).unwrap();
    let second = invoke(&run, &handle, &json!({"test_id": "t1"})).unwrap();
    assert_eq!(second.value["status"], "passed");
    assert_eq!(second.value["run"], 2);
    assert_eq!(second.value["runs_left"], 0);
    let leftovers =
        std::fs::read_dir(fixture.shared.workspace.path().join("runs")).unwrap().count();
    assert_eq!(leftovers, 0);
    let records = fixture.shared.runs();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].failing, vec!["suite::checks_the_value".to_owned()]);
    assert_eq!(records[1].failing.len(), 0);
}

#[test]
fn tests_run_refuses_unlisted_ids_and_runs_past_the_budget() {
    let fixture = fixture(FILES, Arc::new(RuleExecutor::reading("src/value.txt", "good\n")), 1);
    let handle = handle_for(&Role::coder());
    let run = TestsRun::new(Arc::clone(&fixture.shared));
    denied(invoke(&run, &handle, &json!({"test_id": "t9"})));
    let wide = Handle::granting("c", vec![Capability::any("tests.run")], CancelToken::new());
    assert!(matches!(invoke(&run, &wide, &json!({"test_id": "t9"})), Err(ToolError::NotFound(_))));
    invoke(&run, &handle, &json!({"test_id": "t1"})).unwrap();
    assert!(denied(invoke(&run, &handle, &json!({"test_id": "t1"}))).contains("1 test runs"));
    assert_eq!(fixture.shared.runs().len(), 1);
}

#[test]
fn patch_apply_changes_only_the_copy_and_cites_the_cumulative_diff() {
    let fixture = demo();
    let handle = handle_for(&Role::coder());
    let apply = PatchApply::new(Arc::clone(&fixture.shared));
    let before = fixture.shared.workspace.current_digest().unwrap();
    let first = invoke(&apply, &handle, &json!({ "patch": FIX })).unwrap();
    assert_eq!(first.value["applied"][0]["path"], "src/value.txt");
    assert_eq!(first.value["applied"][0]["action"], "modified");
    assert_eq!(first.value["files_changed"], 1);
    assert_eq!(first.value["added_lines"], 1);
    let reference = text(&first.value, "diff");
    assert!(reference.starts_with("diff:"));
    assert_eq!(first.evidence[0].id, &reference["diff:".len()..]);
    assert_ne!(fixture.shared.workspace.current_digest().unwrap(), before);
    assert_eq!(std::fs::read(fixture.original.path().join("src/value.txt")).unwrap(), b"bad\n");
    assert!(fixture.shared.workspace.base_is_untouched().unwrap());
    let readme = "--- a/README.md\n+++ b/README.md\n@@ -1 +1,2 @@\n # demo\n+More words.\n";
    let second = invoke(&apply, &handle, &json!({ "patch": readme })).unwrap();
    assert_eq!(second.value["files_changed"], 2);
    assert_ne!(text(&second.value, "diff"), reference);
    assert_eq!(fixture.shared.diff().unwrap().reference(), text(&second.value, "diff"));
}

#[test]
fn patch_apply_applies_with_an_offset_and_refuses_bad_patches_without_changes() {
    let fixture = demo();
    let handle = handle_for(&Role::coder());
    let apply = PatchApply::new(Arc::clone(&fixture.shared));
    let before = fixture.shared.workspace.current_digest().unwrap();
    let shifted = "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -40,3 +40,3 @@\n pub fn other() -> u32 {\n-    3\n+    4\n }\n";
    invoke(&apply, &handle, &json!({ "patch": shifted })).unwrap();
    let edited = fixture.shared.workspace.tree().read_file(&rel("src/lib.rs"), 1_000).unwrap();
    assert!(String::from_utf8(edited).unwrap().contains("    4\n"));
    let after_good = fixture.shared.workspace.current_digest().unwrap();
    assert_ne!(after_good, before);
    let wrong = "--- a/src/value.txt\n+++ b/src/value.txt\n@@ -1 +1 @@\n-nothing like it\n+good\n";
    invalid(invoke(&apply, &handle, &json!({ "patch": wrong })));
    invalid(invoke(&apply, &handle, &json!({ "patch": "this is not a diff" })));
    invalid(invoke(&apply, &handle, &json!({ "patch": "   " })));
    let missing = "--- a/src/none.txt\n+++ b/src/none.txt\n@@ -1 +1 @@\n-a\n+b\n";
    invalid(invoke(&apply, &handle, &json!({ "patch": missing })));
    let partly = format!("{FIX}--- a/src/none.txt\n+++ b/src/none.txt\n@@ -1 +1 @@\n-a\n+b\n");
    invalid(invoke(&apply, &handle, &json!({ "patch": partly })));
    assert_eq!(fixture.shared.workspace.current_digest().unwrap(), after_good);
}

#[test]
fn patch_apply_refuses_unsafe_targets_before_touching_anything() {
    let fixture = demo();
    let handle = handle_for(&Role::coder());
    let apply = PatchApply::new(Arc::clone(&fixture.shared));
    let before = fixture.shared.workspace.current_digest().unwrap();
    for path in ["../outside.txt", "/etc/passwd", ".git/config", "src/../../x", "a/./b"] {
        let patch = format!("--- /dev/null\n+++ b/{path}\n@@ -0,0 +1 @@\n+x\n");
        let result = invoke(&apply, &handle, &json!({ "patch": patch }));
        assert!(matches!(result, Err(ToolError::Invalid(_))), "{path}: {result:?}");
    }
    fixture.shared.workspace.tree().symlink(&rel("link"), "src/value.txt").unwrap();
    let before_link = fixture.shared.workspace.current_digest().unwrap();
    let through = "--- a/link\n+++ b/link\n@@ -1 +1 @@\n-bad\n+good\n";
    let result = invoke(&apply, &handle, &json!({ "patch": through }));
    assert!(matches!(result, Err(ToolError::Denied(_) | ToolError::Invalid(_))), "{result:?}");
    assert_eq!(fixture.shared.workspace.current_digest().unwrap(), before_link);
    assert_ne!(before, before_link);
    assert_eq!(
        fixture.shared.workspace.tree().read_file(&rel("src/value.txt"), 100).unwrap(),
        b"bad\n"
    );
}

#[test]
fn patch_apply_checks_the_grant_itself_when_no_registry_stands_in_front() {
    let fixture = demo();
    let handle = handle_for(&Role::coder());
    let apply = PatchApply::new(Arc::clone(&fixture.shared));
    let before = fixture.shared.workspace.current_digest().unwrap();
    let manifest = "--- a/Cargo.toml\n+++ b/Cargo.toml\n@@ -1,2 +1,3 @@\n [package]\n name = \"demo\"\n+version = \"2\"\n";
    let mode = "diff --git a/src/value.txt b/src/value.txt\nold mode 100644\nnew mode 100755\n";
    let wanted_in_each = [
        (manifest, "the grant does not allow changing it"),
        (mode, "the grant does not allow changing executable bits"),
    ];
    for (patch, wanted) in wanted_in_each {
        let arguments = json!({ "patch": patch });
        let clock = ManualClock::new(1);
        let execution =
            Execution { call: "c", arguments: &arguments, handle: &handle, clock: &clock };
        let message = denied(apply.execute(&execution));
        assert!(message.contains(wanted), "{message}");
    }
    assert_eq!(fixture.shared.workspace.current_digest().unwrap(), before);
}

#[test]
fn hunks_that_overlap_or_are_out_of_order_are_refused_and_adjacent_ones_are_not() {
    let overlapping = "--- a/src/value.txt\n+++ b/src/value.txt\n@@ -1,2 +1,2 @@\n-a\n-b\n+A\n+B\n@@ -2,2 +2,2 @@\n-b\n-c\n+B\n+C\n";
    assert!(parse_patch(overlapping.as_bytes(), &PatchLimits::default()).is_err());
    let behind_an_insertion = "--- a/src/value.txt\n+++ b/src/value.txt\n@@ -3,0 +4,1 @@\n+inserted\n@@ -3,1 +5,1 @@\n-three\n+THREE\n";
    assert!(parse_patch(behind_an_insertion.as_bytes(), &PatchLimits::default()).is_err());
    let adjacent = "--- a/src/value.txt\n+++ b/src/value.txt\n@@ -1,2 +1,2 @@\n-a\n-b\n+A\n+B\n@@ -3,2 +3,2 @@\n-c\n-d\n+C\n+D\n";
    assert!(parse_patch(adjacent.as_bytes(), &PatchLimits::default()).is_ok());
}

#[test]
fn a_hunk_found_above_its_stated_line_applies_with_a_negative_offset() {
    let directory = tempfile::tempdir().unwrap();
    let root = WorkspaceRoot::create(&directory.path().join("tree")).unwrap();
    let target = rel("src/a.txt");
    root.write_file(&target, b"one\ntwo\nthree\nfour\nfive\n", false, WriteMode::CreateNew)
        .unwrap();
    let parsed = parse_patch(
        b"--- a/src/a.txt\n+++ b/src/a.txt\n@@ -4,1 +4,1 @@\n-two\n+TWO\n",
        &PatchLimits::default(),
    )
    .unwrap();
    let options = ApplyOptions {
        dry_run: false,
        reverse: false,
        max_offset: 5,
        limits: PatchLimits::default(),
    };
    let report = apply_patch(&parsed, &root, &options).unwrap();
    assert_eq!(report.files[0].offsets, vec![-2]);
    assert_eq!(root.read_file(&target, 100).unwrap(), b"one\nTWO\nthree\nfour\nfive\n");
}

#[test]
fn patch_apply_needs_a_grant_for_protected_files_and_mode_changes() {
    let fixture = demo();
    let handle = handle_for(&Role::coder());
    let apply = PatchApply::new(Arc::clone(&fixture.shared));
    let manifest = "--- a/Cargo.toml\n+++ b/Cargo.toml\n@@ -1,2 +1,3 @@\n [package]\n name = \"demo\"\n+version = \"2\"\n";
    assert!(
        denied(invoke(&apply, &handle, &json!({ "patch": manifest })))
            .contains("workspace.write_protected")
    );
    let mode = "diff --git a/src/value.txt b/src/value.txt\nold mode 100644\nnew mode 100755\n";
    assert!(
        denied(invoke(&apply, &handle, &json!({ "patch": mode })))
            .contains("workspace.mode_change")
    );
    let mut open = Role::coder();
    open.permissions =
        Permissions { allow_protected: true, allow_mode_changes: true, ..Permissions::default() };
    let wide = handle_for(&open);
    let reviewed = denied(invoke(&apply, &wide, &json!({ "patch": manifest })));
    assert!(reviewed.contains("protected_path"), "{reviewed}");
    let mode_reviewed = denied(invoke(&apply, &wide, &json!({ "patch": mode })));
    assert!(mode_reviewed.contains("mode_change"), "{mode_reviewed}");
    let permissive = fixture_with(
        FILES,
        Arc::new(RuleExecutor::reading("src/value.txt", "good\n")),
        1,
        ReviewOptions {
            allow_protected: true,
            allow_mode_changes: true,
            ..ReviewOptions::default()
        },
    );
    let both = PatchApply::new(Arc::clone(&permissive.shared));
    invoke(&both, &wide, &json!({ "patch": manifest })).unwrap();
    invoke(&both, &wide, &json!({ "patch": mode })).unwrap();
    let metadata =
        permissive.shared.workspace.tree().metadata(&rel("src/value.txt")).unwrap().unwrap();
    assert!(metadata.is_executable());
}

#[test]
fn patch_apply_refuses_patches_that_weaken_tests_or_carry_secrets() {
    let fixture = demo();
    let handle = handle_for(&Role::coder());
    let apply = PatchApply::new(Arc::clone(&fixture.shared));
    let before = fixture.shared.workspace.current_digest().unwrap();
    let removal = "--- a/tests/check.rs\n+++ /dev/null\n@@ -1,4 +0,0 @@\n-#[test]\n-fn checks_the_value() {\n-    assert_eq!(1, 1);\n-}\n";
    assert!(denied(invoke(&apply, &handle, &json!({ "patch": removal }))).contains("test_deleted"));
    let token = format!("{}{}", "ghp_", "0123456789abcdefghijklmnopqrstuvwxyz");
    let secret = format!("--- a/src/value.txt\n+++ b/src/value.txt\n@@ -1 +1 @@\n-bad\n+{token}\n");
    let message = denied(invoke(&apply, &handle, &json!({ "patch": secret })));
    assert!(message.contains("secret"), "{message}");
    assert!(!message.contains(&token));
    assert_eq!(fixture.shared.workspace.current_digest().unwrap(), before);
}

#[test]
fn diff_show_reports_the_change_its_review_and_a_truncation_flag() {
    let fixture = demo();
    let handle = handle_for(&Role::coder());
    let show = DiffShow::new(Arc::clone(&fixture.shared));
    let empty = invoke(&show, &handle, &json!({})).unwrap();
    assert_eq!(empty.value["files"].as_array().unwrap().len(), 0);
    assert!(empty.value["review"][0]["finding"].as_str().unwrap().contains("empty_patch"));
    let apply = PatchApply::new(Arc::clone(&fixture.shared));
    let applied = invoke(&apply, &handle, &json!({ "patch": FIX })).unwrap();
    let shown = invoke(&show, &handle, &json!({})).unwrap();
    assert_eq!(shown.value["diff"], applied.value["diff"]);
    assert_eq!(shown.value["files"][0]["path"], "src/value.txt");
    assert_eq!(shown.value["review"].as_array().unwrap().len(), 0);
    assert!(shown.value["patch"][0].as_str().unwrap().contains("+good"));
    assert_eq!(shown.value["patch_truncated"], false);
    let big = "line of text that makes the diff large\n".repeat(2_000);
    fixture
        .shared
        .workspace
        .tree()
        .write_file(&rel("big.txt"), big.as_bytes(), false, WriteMode::CreateNew)
        .unwrap();
    let long = invoke(&show, &handle, &json!({})).unwrap();
    assert_eq!(long.value["patch"].as_array().unwrap().len(), 8);
    assert_eq!(long.value["patch_truncated"], true);
}

#[test]
fn chunks_respect_character_boundaries_and_the_chunk_limit() {
    let text = "é".repeat(30);
    let (chunks, cut) = split_chunks(&text, 7, 100);
    assert!(!cut);
    assert_eq!(chunks.concat(), text);
    assert!(chunks.iter().all(|chunk| chunk.len() <= 7));
    let (few, cut) = split_chunks(&"a".repeat(100), 10, 3);
    assert!(cut);
    assert_eq!(few.len(), 3);
    assert_eq!(split_chunks("", 10, 3).0.len(), 0);
}
