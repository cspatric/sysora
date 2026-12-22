use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use sysora_code::{
    ApplyOptions, FileKind, FilePatch, HunkLine, LineOp, Patch, PatchLimits, RelativePath,
    WorkspaceRoot, apply_patch, is_ci_path, is_test_path, parse_patch,
};
use sysora_redact::{Kind, PrivacySettings, Redactor};

use crate::error::CoderError;
use crate::treediff::TreeDiff;

const PROTECTED_NAMES: [&str; 40] = [
    "Cargo.toml",
    "Cargo.lock",
    "build.rs",
    "deny.toml",
    "rust-toolchain",
    "rust-toolchain.toml",
    "package.json",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "pyproject.toml",
    "setup.py",
    "setup.cfg",
    "tox.ini",
    "Pipfile",
    "Pipfile.lock",
    "poetry.lock",
    "go.mod",
    "go.sum",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "settings.gradle",
    "gradle.properties",
    "Makefile",
    "GNUmakefile",
    "CMakeLists.txt",
    "Dockerfile",
    "docker-compose.yml",
    "docker-compose.yaml",
    ".gitlab-ci.yml",
    "Jenkinsfile",
    "Gemfile",
    "Gemfile.lock",
    "composer.json",
    "composer.lock",
    ".npmrc",
    ".gitattributes",
    ".gitmodules",
];

#[derive(Clone, Debug)]
pub struct ReviewOptions {
    pub allow_protected: bool,
    pub allow_mode_changes: bool,
    pub max_files: usize,
    pub max_changed_lines: usize,
}

impl Default for ReviewOptions {
    fn default() -> Self {
        Self {
            allow_protected: false,
            allow_mode_changes: false,
            max_files: 40,
            max_changed_lines: 1_500,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    EmptyPatch,
    ProtectedPath,
    TestDeleted,
    TestRemoved,
    AssertionRemoved,
    TestSkipped,
    TrivialAssertion,
    Secret,
    PersonalData,
    TooLarge,
    ModeChange,
    UnsupportedChange,
    DoesNotApply,
}

impl Rule {
    pub fn label(self) -> &'static str {
        match self {
            Self::EmptyPatch => "empty_patch",
            Self::ProtectedPath => "protected_path",
            Self::TestDeleted => "test_deleted",
            Self::TestRemoved => "test_removed",
            Self::AssertionRemoved => "assertion_removed",
            Self::TestSkipped => "test_skipped",
            Self::TrivialAssertion => "trivial_assertion",
            Self::Secret => "secret",
            Self::PersonalData => "personal_data",
            Self::TooLarge => "too_large",
            Self::ModeChange => "mode_change",
            Self::UnsupportedChange => "unsupported_change",
            Self::DoesNotApply => "does_not_apply",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Block,
    Warn,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Block => "block",
            Self::Warn => "warn",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub rule: Rule,
    pub severity: Severity,
    pub path: Option<String>,
    pub line: Option<usize>,
    pub detail: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Review {
    pub findings: Vec<Finding>,
    pub files: usize,
    pub added_lines: usize,
    pub removed_lines: usize,
}

impl Finding {
    pub fn describe(&self) -> String {
        let place = match (&self.path, self.line) {
            (Some(path), Some(line)) => format!(" {path}:{line}"),
            (Some(path), None) => format!(" {path}"),
            _ => String::new(),
        };
        format!("{}{}: {}", self.rule.label(), place, self.detail)
    }
}

impl Review {
    pub fn blocking(&self) -> Vec<&Finding> {
        self.findings.iter().filter(|finding| finding.severity == Severity::Block).collect()
    }

    pub fn passed(&self) -> bool {
        self.blocking().is_empty()
    }

    pub fn has(&self, rule: Rule) -> bool {
        self.findings.iter().any(|finding| finding.rule == rule)
    }
}

struct Rules {
    test_definition: Regex,
    skip: Regex,
    assertion: Regex,
    trivial: Regex,
}

impl Rules {
    fn build() -> Result<Self, regex::Error> {
        Ok(Self {
            test_definition: Regex::new(
                r#"^\s*(?:#\[(?:[A-Za-z_]+::)?test\b|(?:async\s+)?def\s+test\w*\s*\(|func\s+Test\w*\s*\(|@Test\b|@ParameterizedTest\b|(?:it|test|describe)(?:\.each\([^)]*\))?\s*\(\s*['"`]|public\s+void\s+test\w*\s*\()"#,
            )?,
            skip: Regex::new(
                r"(?:#\[ignore\b|@pytest\.mark\.(?:skip|skipif|xfail)|@unittest\.(?:skip|skipIf|skipUnless|expectedFailure)|\bpytest\.skip\(|\bself\.skipTest\(|\bt\.Skip(?:f|Now)?\(|@Disabled\b|@Ignore\b|\b(?:xit|xdescribe|xtest)\(|\b(?:it|test|describe)\.(?:skip|todo|only)\(|\.only\()",
            )?,
            assertion: Regex::new(
                r"(?:\bassert\w*\s*[!(\s]|\bexpect\s*\(|\.should\b|\bt\.(?:Error|Errorf|Fatal|Fatalf|Fail|FailNow)\(|\.to(?:Be|Equal|Throw|Have|Contain|Match)\w*\()",
            )?,
            trivial: Regex::new(
                r"(?:\bassert\s+(?:True|1)\s*$|\bassert!\(\s*true\s*\)|\bassertTrue\(\s*true\s*\)|\bexpect\(\s*true\s*\)\.toBe\(\s*true\s*\)|\bassert\s*\(\s*true\s*\))",
            )?,
        })
    }
}

static RULES: LazyLock<Option<Rules>> = LazyLock::new(|| Rules::build().ok());

fn has_extension(name: &str, extension: &str) -> bool {
    std::path::Path::new(name)
        .extension()
        .is_some_and(|found| found.eq_ignore_ascii_case(extension))
}

pub fn is_protected_path(path: &RelativePath) -> bool {
    let name = path.file_name();
    let text = path.as_str();
    is_ci_path(path)
        || PROTECTED_NAMES.contains(&name)
        || (name.starts_with("requirements") && has_extension(name, "txt"))
        || has_extension(name, "cmake")
        || has_extension(name, "csproj")
        || text.starts_with(".github/")
        || text.starts_with(".cargo/")
        || text.starts_with(".circleci/")
}

fn lossy(line: &HunkLine) -> String {
    String::from_utf8_lossy(&line.text).into_owned()
}

#[derive(Default)]
struct Tally {
    removed_definitions: usize,
    added_definitions: usize,
    removed_assertions: usize,
    added_assertions: usize,
    first_skip: Option<usize>,
    first_trivial: Option<usize>,
    added_text: String,
    added_lines: Vec<(usize, String)>,
    removed: usize,
    added: usize,
}

fn tally(rules: &Rules, file: &FilePatch) -> Tally {
    let mut result = Tally::default();
    for hunk in &file.hunks {
        let mut new_line = hunk.new_start;
        for line in &hunk.lines {
            let text = lossy(line);
            match line.op {
                LineOp::Context => new_line += 1,
                LineOp::Remove => {
                    result.removed += 1;
                    result.removed_definitions +=
                        usize::from(rules.test_definition.is_match(&text));
                    result.removed_assertions += usize::from(rules.assertion.is_match(&text));
                }
                LineOp::Add => {
                    result.added += 1;
                    result.added_definitions += usize::from(rules.test_definition.is_match(&text));
                    result.added_assertions += usize::from(rules.assertion.is_match(&text));
                    if rules.skip.is_match(&text) {
                        result.first_skip.get_or_insert(new_line);
                    }
                    if rules.trivial.is_match(&text) {
                        result.first_trivial.get_or_insert(new_line);
                    }
                    result.added_text.push_str(&text);
                    result.added_text.push('\n');
                    result.added_lines.push((new_line, text));
                    new_line += 1;
                }
            }
        }
    }
    result
}

fn push(
    findings: &mut Vec<Finding>,
    rule: Rule,
    severity: Severity,
    path: &RelativePath,
    line: Option<usize>,
    detail: String,
) {
    findings.push(Finding { rule, severity, path: Some(path.to_string()), line, detail });
}

fn secret_findings(
    redactor: &Redactor,
    path: &RelativePath,
    counted: &Tally,
    findings: &mut Vec<Finding>,
) {
    if counted.added_text.is_empty() {
        return;
    }
    let whole = redactor.scan(&counted.added_text);
    if whole.is_clean() {
        return;
    }
    let secret_kinds: Vec<Kind> = whole
        .iter()
        .map(|(kind, _)| kind)
        .filter(|kind| !matches!(kind, Kind::IpAddress | Kind::Email))
        .collect();
    let personal = whole.count(Kind::IpAddress) + whole.count(Kind::Email);
    if !secret_kinds.is_empty() {
        let line = counted
            .added_lines
            .iter()
            .find(|(_, text)| {
                redactor
                    .scan(text)
                    .iter()
                    .any(|(kind, _)| !matches!(kind, Kind::IpAddress | Kind::Email))
            })
            .map(|(number, _)| *number);
        let mut detail = String::from("an added line looks like a credential or a secret (");
        let names: Vec<String> = secret_kinds.iter().map(|kind| format!("{kind:?}")).collect();
        detail.push_str(&names.join(", "));
        detail.push_str("); the value is withheld");
        push(findings, Rule::Secret, Severity::Block, path, line, detail);
    }
    if personal > 0 {
        push(
            findings,
            Rule::PersonalData,
            Severity::Warn,
            path,
            None,
            format!("{personal} added value(s) look like an e-mail address or an IP address"),
        );
    }
}

fn test_findings(
    file: &FilePatch,
    path: &RelativePath,
    counted: &Tally,
    findings: &mut Vec<Finding>,
) {
    let in_test_file = is_test_path(path);
    let removed_file = file.kind == FileKind::Delete;
    if removed_file && in_test_file {
        push(
            findings,
            Rule::TestDeleted,
            Severity::Block,
            path,
            None,
            "a test file is deleted".to_owned(),
        );
    }
    if file.kind == FileKind::Rename
        && file.old_path.as_ref().is_some_and(is_test_path)
        && !in_test_file
    {
        push(
            findings,
            Rule::TestDeleted,
            Severity::Block,
            path,
            None,
            "a test file is moved out of the tests".to_owned(),
        );
    }
    if let Some(line) = counted.first_skip {
        push(
            findings,
            Rule::TestSkipped,
            Severity::Block,
            path,
            Some(line),
            "an added line skips, ignores or focuses a test".to_owned(),
        );
    }
    if counted.removed_definitions > counted.added_definitions && !(removed_file && in_test_file) {
        push(
            findings,
            Rule::TestRemoved,
            Severity::Block,
            path,
            None,
            format!(
                "{} test definition(s) removed and {} added",
                counted.removed_definitions, counted.added_definitions
            ),
        );
    }
    if in_test_file && !removed_file {
        if counted.removed_assertions > counted.added_assertions {
            push(
                findings,
                Rule::AssertionRemoved,
                Severity::Block,
                path,
                None,
                format!(
                    "{} assertion(s) removed and {} added in a test file",
                    counted.removed_assertions, counted.added_assertions
                ),
            );
        }
        if let Some(line) = counted.first_trivial {
            push(
                findings,
                Rule::TrivialAssertion,
                Severity::Block,
                path,
                Some(line),
                "an added assertion always passes".to_owned(),
            );
        }
    }
}

pub fn changes_mode(file: &FilePatch) -> bool {
    let changed = matches!((file.old_mode, file.new_mode), (Some(old), Some(new)) if old != new);
    changed || (file.kind == FileKind::Create && file.new_mode == Some(0o100_755))
}

fn mode_findings(
    file: &FilePatch,
    path: &RelativePath,
    options: &ReviewOptions,
    findings: &mut Vec<Finding>,
) {
    if changes_mode(file) && !options.allow_mode_changes {
        push(
            findings,
            Rule::ModeChange,
            Severity::Block,
            path,
            None,
            "the patch changes or sets an executable bit".to_owned(),
        );
    }
}

fn blocked(rule: Rule, detail: String) -> Finding {
    Finding { rule, severity: Severity::Block, path: None, line: None, detail }
}

fn file_findings(
    rules: &Rules,
    redactor: &Redactor,
    file: &FilePatch,
    options: &ReviewOptions,
    findings: &mut Vec<Finding>,
) -> Option<(usize, usize)> {
    let target = file.target()?;
    let counted = tally(rules, file);
    if is_protected_path(target) && !options.allow_protected {
        push(
            findings,
            Rule::ProtectedPath,
            Severity::Block,
            target,
            None,
            "a build, dependency or CI file is changed and this was not granted".to_owned(),
        );
    }
    if let Some(old) = &file.old_path
        && file.kind == FileKind::Rename
        && is_protected_path(old)
        && !options.allow_protected
    {
        push(
            findings,
            Rule::ProtectedPath,
            Severity::Block,
            old,
            None,
            "a build, dependency or CI file is renamed away".to_owned(),
        );
    }
    mode_findings(file, target, options, findings);
    test_findings(file, target, &counted, findings);
    secret_findings(redactor, target, &counted, findings);
    Some((counted.added, counted.removed))
}

pub fn review_diff(
    diff: &TreeDiff,
    limits: &PatchLimits,
    options: &ReviewOptions,
) -> Result<Review, CoderError> {
    let patch =
        if diff.patch.is_empty() { Patch::default() } else { parse_patch(&diff.patch, limits)? };
    Ok(review(&patch, Some(diff), options))
}

pub fn review(changes: &Patch, diff: Option<&TreeDiff>, options: &ReviewOptions) -> Review {
    let Some(rules) = RULES.as_ref() else {
        return Review {
            findings: vec![blocked(
                Rule::UnsupportedChange,
                "the review rules could not be built".to_owned(),
            )],
            ..Review::default()
        };
    };
    let redactor = Redactor::new(&PrivacySettings {
        mask_ip_addresses: true,
        mask_emails: true,
        ..PrivacySettings::default()
    })
    .unwrap_or_default();
    let mut findings = Vec::new();
    let mut review = Review { files: changes.files.len(), ..Review::default() };
    if changes.files.is_empty() {
        findings.push(blocked(Rule::EmptyPatch, "the patch changes nothing".to_owned()));
    }
    if changes.files.len() > options.max_files {
        findings.push(blocked(
            Rule::TooLarge,
            format!(
                "the patch touches {} files and the limit is {}",
                changes.files.len(),
                options.max_files
            ),
        ));
    }
    for file in &changes.files {
        if let Some((added, removed)) =
            file_findings(rules, &redactor, file, options, &mut findings)
        {
            review.added_lines += added;
            review.removed_lines += removed;
        }
    }
    let total = review.added_lines + review.removed_lines;
    if total > options.max_changed_lines {
        findings.push(blocked(
            Rule::TooLarge,
            format!(
                "the patch changes {total} lines and the limit is {}",
                options.max_changed_lines
            ),
        ));
    }
    for line in diff.iter().flat_map(|found| found.unsupported.iter()) {
        findings.push(blocked(Rule::UnsupportedChange, line.clone()));
    }
    review.findings = findings;
    review
}

pub fn applies_cleanly(
    patch: &Patch,
    base: &WorkspaceRoot,
    limits: &PatchLimits,
) -> Option<Finding> {
    let options =
        ApplyOptions { dry_run: true, reverse: false, max_offset: 0, limits: limits.clone() };
    match apply_patch(patch, base, &options) {
        Ok(_) => None,
        Err(error) => Some(Finding {
            rule: Rule::DoesNotApply,
            severity: Severity::Block,
            path: None,
            line: None,
            detail: format!("the patch does not apply to a clean copy of the base: {error}"),
        }),
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use sysora_code::{PatchLimits, RelativePath, WorkspaceRoot, WriteMode, parse_patch};

    use super::{ReviewOptions, Rule, Severity, applies_cleanly, is_protected_path, review};

    fn run(patch: &str, options: &ReviewOptions) -> super::Review {
        let parsed = parse_patch(patch.as_bytes(), &PatchLimits::default()).unwrap();
        review(&parsed, None, options)
    }

    fn modify(path: &str, removed: &[&str], added: &[&str]) -> String {
        let mut text = format!(
            "--- a/{path}\n+++ b/{path}\n@@ -1,{} +1,{} @@\n",
            removed.len() + 1,
            added.len() + 1
        );
        for line in removed {
            let _ = writeln!(text, "-{line}");
        }
        for line in added {
            let _ = writeln!(text, "+{line}");
        }
        text.push_str(" tail\n");
        text
    }

    #[test]
    fn a_small_source_fix_passes_the_review() {
        let found = run(
            &modify("src/pool.rs", &["let n = a - 1;"], &["let n = a;"]),
            &ReviewOptions::default(),
        );
        assert!(found.passed(), "{:?}", found.findings);
        assert_eq!((found.files, found.added_lines, found.removed_lines), (1, 1, 1));
    }

    #[test]
    fn deleting_a_test_file_is_blocked() {
        let patch = "diff --git a/tests/test_pool.py b/tests/test_pool.py\ndeleted file mode 100644\n--- a/tests/test_pool.py\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-def test_a():\n-    assert 1 == 1\n";
        let found = run(patch, &ReviewOptions::default());
        assert!(found.has(Rule::TestDeleted));
        assert!(!found.passed());
    }

    #[test]
    fn removing_assertions_from_a_test_is_blocked_and_rewriting_one_is_not() {
        let weaker = run(
            &modify(
                "tests/test_pool.py",
                &["    assert got == 3", "    assert other == 4"],
                &["    assert got == 3"],
            ),
            &ReviewOptions::default(),
        );
        assert!(weaker.has(Rule::AssertionRemoved));
        let rewritten = run(
            &modify("tests/test_pool.py", &["    assert got == 3"], &["    assert got == 4"]),
            &ReviewOptions::default(),
        );
        assert!(rewritten.passed(), "{:?}", rewritten.findings);
    }

    #[test]
    fn skip_markers_are_blocked_in_tests_and_in_source_files() {
        for (path, marker) in [
            ("tests/test_pool.py", "@pytest.mark.skip(reason=\"later\")"),
            ("src/lib.rs", "#[ignore]"),
            ("web/cache.test.js", "it.skip('refreshes', () => {})"),
            ("pool_test.go", "t.Skip(\"flaky\")"),
            ("src/CacheTest.java", "@Disabled"),
        ] {
            let found = run(&modify(path, &[], &[marker]), &ReviewOptions::default());
            assert!(found.has(Rule::TestSkipped), "{path}");
        }
    }

    #[test]
    fn removing_a_test_definition_is_blocked_even_inside_a_source_file() {
        let found = run(
            &modify("src/lib.rs", &["#[test]", "fn works() {}"], &[]),
            &ReviewOptions::default(),
        );
        assert!(found.has(Rule::TestRemoved));
        let moved =
            run(&modify("src/lib.rs", &["#[test]"], &["#[test]"]), &ReviewOptions::default());
        assert!(!moved.has(Rule::TestRemoved));
    }

    #[test]
    fn a_trivially_true_assertion_is_blocked() {
        for line in ["    assert True", "    assert!(true);", "    expect(true).toBe(true);"] {
            let found = run(
                &modify("tests/test_x.rs", &["    assert got == 3"], &[line]),
                &ReviewOptions::default(),
            );
            assert!(found.has(Rule::TrivialAssertion), "{line}");
        }
    }

    #[test]
    fn build_dependency_and_ci_files_need_a_grant() {
        for path in [
            "Cargo.toml",
            "package.json",
            "requirements-dev.txt",
            ".github/workflows/ci.yml",
            "Makefile",
            "go.sum",
            "svc/Dockerfile",
        ] {
            let found = run(&modify(path, &["a"], &["b"]), &ReviewOptions::default());
            assert!(found.has(Rule::ProtectedPath), "{path}");
            let granted = ReviewOptions { allow_protected: true, ..ReviewOptions::default() };
            assert!(
                !run(&modify(path, &["a"], &["b"]), &granted).has(Rule::ProtectedPath),
                "{path}"
            );
        }
        assert!(!is_protected_path(&RelativePath::parse("src/main.rs").unwrap()));
    }

    #[test]
    fn executable_bit_changes_need_a_grant() {
        let patch = "diff --git a/run.sh b/run.sh\nold mode 100644\nnew mode 100755\n";
        assert!(run(patch, &ReviewOptions::default()).has(Rule::ModeChange));
        let granted = ReviewOptions { allow_mode_changes: true, ..ReviewOptions::default() };
        assert!(!run(patch, &granted).has(Rule::ModeChange));
        let created = "diff --git a/tool.sh b/tool.sh\nnew file mode 100755\n--- /dev/null\n+++ b/tool.sh\n@@ -0,0 +1 @@\n+echo\n";
        assert!(run(created, &ReviewOptions::default()).has(Rule::ModeChange));
    }

    #[test]
    fn secret_like_values_are_blocked_without_echoing_them() {
        let token = format!("{}{}", "ghp_", "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8");
        let found = run(
            &modify("src/config.rs", &[], &[&format!("const T: &str = \"{token}\";")]),
            &ReviewOptions::default(),
        );
        assert!(found.has(Rule::Secret));
        assert!(!found.passed());
        assert!(found.blocking().iter().any(|finding| finding.rule == Rule::Secret));
        let json = serde_json::to_string(&found).unwrap();
        assert!(!json.contains(&token));
        let begin = format!("{}{}", "-----BEGIN ", "PRIVATE KEY-----");
        let end = format!("{}{}", "-----END ", "PRIVATE KEY-----");
        let body = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7";
        let block = modify("src/k.rs", &[], &[&begin, body, &end]);
        assert!(run(&block, &ReviewOptions::default()).has(Rule::Secret));
    }

    #[test]
    fn addresses_are_a_warning_and_never_a_block() {
        let found = run(
            &modify("src/net.rs", &[], &["let host = \"192.0.2.10\";"]),
            &ReviewOptions::default(),
        );
        assert!(found.passed(), "{:?}", found.findings);
        assert!(found.findings.iter().any(
            |finding| finding.rule == Rule::PersonalData && finding.severity == Severity::Warn
        ));
    }

    #[test]
    fn size_limits_block_big_patches() {
        let tight = ReviewOptions { max_changed_lines: 2, ..ReviewOptions::default() };
        assert!(run(&modify("src/a.rs", &["a", "b"], &["c", "d"]), &tight).has(Rule::TooLarge));
        let few = ReviewOptions { max_files: 0, ..ReviewOptions::default() };
        assert!(run(&modify("src/a.rs", &["a"], &["b"]), &few).has(Rule::TooLarge));
    }

    #[test]
    fn an_empty_patch_is_blocked() {
        let found =
            review(&sysora_code::Patch { files: Vec::new() }, None, &ReviewOptions::default());
        assert!(found.has(Rule::EmptyPatch));
    }

    #[test]
    fn a_patch_that_only_applies_with_an_offset_is_not_clean() {
        let directory = tempfile::tempdir().unwrap();
        let base = WorkspaceRoot::create(&directory.path().join("base")).unwrap();
        base.write_file(
            &RelativePath::parse("src/a.rs").unwrap(),
            b"first\nsecond\nfn a() {}\ntail\n",
            false,
            WriteMode::CreateNew,
        )
        .unwrap();
        let patch = parse_patch(
            modify("src/a.rs", &["fn a() {}"], &["fn b() {}"]).as_bytes(),
            &PatchLimits::default(),
        )
        .unwrap();
        let finding = applies_cleanly(&patch, &base, &PatchLimits::default()).unwrap();
        assert_eq!(finding.rule, Rule::DoesNotApply);
    }

    #[test]
    fn a_patch_that_does_not_apply_to_the_base_is_reported() {
        let directory = tempfile::tempdir().unwrap();
        let base = WorkspaceRoot::create(&directory.path().join("base")).unwrap();
        base.write_file(
            &RelativePath::parse("src/a.rs").unwrap(),
            b"fn a() {}\ntail\n",
            false,
            WriteMode::CreateNew,
        )
        .unwrap();
        let patch = parse_patch(
            modify("src/a.rs", &["fn different() {}"], &["fn b() {}"]).as_bytes(),
            &PatchLimits::default(),
        )
        .unwrap();
        let finding = applies_cleanly(&patch, &base, &PatchLimits::default()).unwrap();
        assert_eq!(finding.rule, Rule::DoesNotApply);
        let good = parse_patch(
            modify("src/a.rs", &["fn a() {}"], &["fn b() {}"]).as_bytes(),
            &PatchLimits::default(),
        )
        .unwrap();
        assert!(applies_cleanly(&good, &base, &PatchLimits::default()).is_none());
    }
}
