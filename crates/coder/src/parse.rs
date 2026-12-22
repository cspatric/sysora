use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

use crate::util::clip;

pub const MAX_TESTS: usize = 20_000;
const MAX_NAME_BYTES: usize = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TestStatus {
    Passed,
    Skipped,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TestResult {
    pub name: String,
    pub status: TestStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputFormat {
    Libtest,
    Pytest,
    Unittest,
    GoTest,
    Tap,
    Spec,
    JunitSummary,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Parsed {
    pub format: Option<OutputFormat>,
    pub per_test: bool,
    pub tests: Vec<TestResult>,
    pub passed: usize,
    pub failed: usize,
    pub skipped: usize,
    pub truncated: bool,
}

impl Parsed {
    pub fn recognized(&self) -> bool {
        self.format.is_some()
    }

    pub fn failing(&self) -> Vec<&str> {
        self.tests
            .iter()
            .filter(|test| test.status == TestStatus::Failed)
            .map(|test| test.name.as_str())
            .collect()
    }

    fn from_tests(format: OutputFormat, results: Vec<TestResult>) -> Self {
        let mut merged: BTreeMap<String, TestStatus> = BTreeMap::new();
        let mut order: Vec<String> = Vec::new();
        let mut truncated = false;
        for result in results {
            let name = clip(&result.name, MAX_NAME_BYTES);
            if let Some(status) = merged.get_mut(&name) {
                *status = (*status).max(result.status);
            } else {
                if order.len() >= MAX_TESTS {
                    truncated = true;
                    continue;
                }
                order.push(name.clone());
                merged.insert(name, result.status);
            }
        }
        let tests: Vec<TestResult> = order
            .into_iter()
            .filter_map(|name| merged.get(&name).map(|status| TestResult { name, status: *status }))
            .collect();
        let count = |wanted: TestStatus| tests.iter().filter(|test| test.status == wanted).count();
        Self {
            format: Some(format),
            per_test: true,
            passed: count(TestStatus::Passed),
            failed: count(TestStatus::Failed),
            skipped: count(TestStatus::Skipped),
            tests,
            truncated,
        }
    }
}

struct Parsers {
    libtest: Regex,
    running: Regex,
    pytest: Regex,
    pytest_summary: Regex,
    unittest: Regex,
    go_result: Regex,
    go_package: Regex,
    tap: Regex,
    subtest: Regex,
    spec: Regex,
    suite: Regex,
    junit: Regex,
}

impl Parsers {
    fn build() -> Result<Self, regex::Error> {
        Ok(Self {
            libtest: Regex::new(r"^test (?P<name>.+?) \.\.\. (?P<result>ok|FAILED|ignored)\b")?,
            running: Regex::new(r"^\s*(?:Running|Doc-tests) (?P<label>.+?)(?: \(.*\))?\s*$")?,
            pytest: Regex::new(
                r"^(?:\[gw[0-9]+\] \[ *[0-9]+%\] )?(?:(?P<first>PASSED|FAILED|ERROR|SKIPPED|XFAIL|XPASS) (?P<lead>\S+::\S.*?)|(?P<name>\S+::\S.*?) (?P<last>PASSED|FAILED|ERROR|SKIPPED|XFAIL|XPASS))(?: .*)?$",
            )?,
            pytest_summary: Regex::new(
                r"^(?P<result>FAILED|ERROR) (?P<name>\S+::\S+?)(?: - .*)?$",
            )?,
            unittest: Regex::new(
                r"^(?P<name>\w+ \([\w.]+\)) \.\.\. (?P<result>ok|FAIL|ERROR|skipped.*|expected failure|unexpected success)$",
            )?,
            go_result: Regex::new(r"^\s*--- (?P<result>PASS|FAIL|SKIP): (?P<name>\S+)")?,
            go_package: Regex::new(r"^(?:ok|FAIL|\?)\s+(?P<package>\S+)")?,
            tap: Regex::new(
                r"^(?P<indent>\s*)(?P<status>not ok|ok) +[0-9]+(?: +-)? *(?P<name>[^#]*?) *(?P<directive>#.*)?$",
            )?,
            subtest: Regex::new(r"^(?P<indent>\s*)# Subtest: (?P<name>.+?)\s*$")?,
            spec: Regex::new(
                r"^(?P<indent>\s*)(?P<mark>✔|✓|✖|✕|﹣) (?P<name>.+?)(?: \([0-9.]+ ?m?s\))?(?: # SKIP.*)?$",
            )?,
            suite: Regex::new(r"^\s*▶ (?P<name>.+?)(?: \([0-9.]+ ?m?s\))?\s*$")?,
            junit: Regex::new(
                r"^\[(?:INFO|ERROR|WARNING)\] Tests run: (?P<run>[0-9]+), Failures: (?P<failures>[0-9]+), Errors: (?P<errors>[0-9]+), Skipped: (?P<skipped>[0-9]+)\s*$",
            )?,
        })
    }
}

static PARSERS: LazyLock<Option<Parsers>> = LazyLock::new(|| Parsers::build().ok());

fn libtest(parsers: &Parsers, text: &str) -> Vec<TestResult> {
    let mut label = String::new();
    let mut results = Vec::new();
    for line in text.lines() {
        if let Some(captures) = parsers.running.captures(line) {
            captures["label"].clone_into(&mut label);
            continue;
        }
        if let Some(captures) = parsers.libtest.captures(line) {
            let status = match &captures["result"] {
                "ok" => TestStatus::Passed,
                "ignored" => TestStatus::Skipped,
                _ => TestStatus::Failed,
            };
            let name = if label.is_empty() {
                captures["name"].to_owned()
            } else {
                format!("{label} :: {}", &captures["name"])
            };
            results.push(TestResult { name, status });
        }
    }
    results
}

fn pytest(parsers: &Parsers, text: &str) -> Vec<TestResult> {
    let mut results = Vec::new();
    for line in text.lines() {
        if let Some(captures) = parsers.pytest.captures(line) {
            let (name, result) = match (captures.name("lead"), captures.name("first")) {
                (Some(lead), Some(first)) => (lead.as_str(), first.as_str()),
                _ => (
                    captures.name("name").map_or("", |found| found.as_str()),
                    captures.name("last").map_or("", |found| found.as_str()),
                ),
            };
            let status = match result {
                "PASSED" | "XFAIL" => TestStatus::Passed,
                "SKIPPED" => TestStatus::Skipped,
                _ => TestStatus::Failed,
            };
            results.push(TestResult { name: name.trim().to_owned(), status });
        } else if let Some(captures) = parsers.pytest_summary.captures(line) {
            results.push(TestResult {
                name: captures["name"].trim().to_owned(),
                status: TestStatus::Failed,
            });
        }
    }
    results
}

fn unittest(parsers: &Parsers, text: &str) -> Vec<TestResult> {
    text.lines()
        .filter_map(|line| parsers.unittest.captures(line))
        .map(|captures| {
            let status = match &captures["result"] {
                "ok" | "expected failure" => TestStatus::Passed,
                "FAIL" | "ERROR" | "unexpected success" => TestStatus::Failed,
                _ => TestStatus::Skipped,
            };
            TestResult { name: captures["name"].to_owned(), status }
        })
        .collect()
}

fn go_tests(parsers: &Parsers, text: &str) -> Vec<TestResult> {
    let mut results = Vec::new();
    let mut pending: Vec<TestResult> = Vec::new();
    for line in text.lines() {
        if let Some(captures) = parsers.go_result.captures(line) {
            let status = match &captures["result"] {
                "PASS" => TestStatus::Passed,
                "SKIP" => TestStatus::Skipped,
                _ => TestStatus::Failed,
            };
            pending.push(TestResult { name: captures["name"].to_owned(), status });
        } else if let Some(captures) = parsers.go_package.captures(line) {
            for mut test in pending.drain(..) {
                test.name = format!("{} :: {}", &captures["package"], test.name);
                results.push(test);
            }
        }
    }
    results.append(&mut pending);
    results
}

fn tap(parsers: &Parsers, text: &str) -> Vec<TestResult> {
    let mut stack: Vec<(usize, String)> = Vec::new();
    let mut parents: BTreeSet<String> = BTreeSet::new();
    let mut results: Vec<(String, TestResult)> = Vec::new();
    for line in text.lines() {
        if let Some(captures) = parsers.subtest.captures(line) {
            let indent = captures["indent"].len();
            while stack.last().is_some_and(|(level, _)| *level >= indent) {
                stack.pop();
            }
            stack.push((indent, captures["name"].to_owned()));
            continue;
        }
        let Some(captures) = parsers.tap.captures(line) else {
            continue;
        };
        let indent = captures["indent"].len();
        let own = captures["name"].trim().to_owned();
        if own.is_empty() {
            continue;
        }
        let directive = captures.name("directive").map_or("", |found| found.as_str());
        let status = if directive.to_ascii_uppercase().contains("SKIP") {
            TestStatus::Skipped
        } else if &captures["status"] == "ok" {
            TestStatus::Passed
        } else {
            TestStatus::Failed
        };
        let ancestors: Vec<&str> = stack
            .iter()
            .filter(|(level, _)| *level < indent)
            .map(|(_, name)| name.as_str())
            .collect();
        let full = if ancestors.is_empty() {
            own.clone()
        } else {
            format!("{} > {own}", ancestors.join(" > "))
        };
        if !ancestors.is_empty() {
            parents.insert(ancestors.join(" > "));
        }
        results.push((full.clone(), TestResult { name: full, status }));
        while stack.last().is_some_and(|(level, name)| *level >= indent && name == &own) {
            stack.pop();
        }
    }
    results
        .into_iter()
        .filter(|(full, _)| !parents.contains(full))
        .map(|(_, result)| result)
        .collect()
}

fn spec(parsers: &Parsers, text: &str) -> Vec<TestResult> {
    let suites: BTreeSet<String> = text
        .lines()
        .filter_map(|line| parsers.suite.captures(line))
        .map(|captures| captures["name"].to_owned())
        .collect();
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let mut results = Vec::new();
    for line in text.lines() {
        let Some(captures) = parsers.spec.captures(line) else {
            continue;
        };
        let name = captures["name"].trim().to_owned();
        if suites.contains(&name) {
            continue;
        }
        let status = match &captures["mark"] {
            "✔" | "✓" => TestStatus::Passed,
            "✖" | "✕" => TestStatus::Failed,
            _ => TestStatus::Skipped,
        };
        let count = seen.entry(name.clone()).or_default();
        *count += 1;
        let name = if *count > 1 { format!("{name} #{count}") } else { name };
        results.push(TestResult { name, status });
    }
    results
}

fn junit(parsers: &Parsers, text: &str) -> Option<Parsed> {
    let line = text.lines().filter_map(|line| parsers.junit.captures(line)).next_back()?;
    let number = |name: &str| line[name].parse::<usize>().unwrap_or(0);
    let failed = number("failures") + number("errors");
    let skipped = number("skipped");
    let run = number("run");
    Some(Parsed {
        format: Some(OutputFormat::JunitSummary),
        per_test: false,
        tests: Vec::new(),
        passed: run.saturating_sub(failed + skipped),
        failed,
        skipped,
        truncated: false,
    })
}

pub fn parse(output: &str) -> Parsed {
    let Some(parsers) = PARSERS.as_ref() else {
        return Parsed::default();
    };
    let candidates = [
        (OutputFormat::Libtest, libtest(parsers, output)),
        (OutputFormat::Pytest, pytest(parsers, output)),
        (OutputFormat::Unittest, unittest(parsers, output)),
        (OutputFormat::GoTest, go_tests(parsers, output)),
        (OutputFormat::Tap, tap(parsers, output)),
        (OutputFormat::Spec, spec(parsers, output)),
    ];
    let best = candidates
        .into_iter()
        .filter(|(_, tests)| !tests.is_empty())
        .max_by_key(|(_, tests)| tests.len());
    if let Some((format, tests)) = best {
        return Parsed::from_tests(format, tests);
    }
    junit(parsers, output).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{OutputFormat, Parsers, TestStatus, parse};

    fn status(parsed: &super::Parsed, name: &str) -> Option<TestStatus> {
        parsed.tests.iter().find(|test| test.name == name).map(|test| test.status)
    }

    #[test]
    fn every_pattern_compiles() {
        let built = Parsers::build();
        assert!(built.is_ok(), "{:?}", built.err());
    }

    #[test]
    fn libtest_output_is_parsed_per_binary_with_counts() {
        let text = "   Running unittests src/lib.rs (target/debug/deps/pool-1f2e3d)\n\nrunning 3 tests\ntest tests::drains ... ok\ntest tests::refreshes ... FAILED\ntest tests::slow ... ignored\n\ntest result: FAILED. 1 passed; 1 failed; 1 ignored\n   Doc-tests pool\ntest src/lib.rs - run (line 3) ... ok\n";
        let parsed = parse(text);
        assert_eq!(parsed.format, Some(OutputFormat::Libtest));
        assert_eq!(
            status(&parsed, "unittests src/lib.rs :: tests::refreshes"),
            Some(TestStatus::Failed)
        );
        assert_eq!(status(&parsed, "pool :: src/lib.rs - run (line 3)"), Some(TestStatus::Passed));
        assert_eq!((parsed.passed, parsed.failed, parsed.skipped), (2, 1, 1));
        assert_eq!(parsed.failing(), vec!["unittests src/lib.rs :: tests::refreshes"]);
    }

    #[test]
    fn pytest_verbose_output_and_the_failure_summary_agree() {
        let text = "collected 3 items\n\ntests/test_pool.py::test_a PASSED                      [ 33%]\ntests/test_pool.py::test_b FAILED                      [ 66%]\ntests/test_pool.py::test_c SKIPPED (not now)           [100%]\n\n=========== short test summary info ============\nFAILED tests/test_pool.py::test_b - assert 1 == 2\n== 1 failed, 1 passed, 1 skipped in 0.03s ==\n";
        let parsed = parse(text);
        assert_eq!(parsed.format, Some(OutputFormat::Pytest));
        assert_eq!(parsed.tests.len(), 3);
        assert_eq!(status(&parsed, "tests/test_pool.py::test_b"), Some(TestStatus::Failed));
        assert_eq!(status(&parsed, "tests/test_pool.py::test_c"), Some(TestStatus::Skipped));
        assert_eq!((parsed.passed, parsed.failed, parsed.skipped), (1, 1, 1));
    }

    #[test]
    fn unittest_verbose_output_is_parsed() {
        let text = "test_drain (pool.tests.test_worker.WorkerTest.test_drain) ... ok\ntest_refresh (pool.tests.test_worker.WorkerTest.test_refresh) ... FAIL\ntest_idle (pool.tests.test_worker.WorkerTest.test_idle) ... skipped 'later'\n\nRan 3 tests in 0.002s\n\nFAILED (failures=1, skipped=1)\n";
        let parsed = parse(text);
        assert_eq!(parsed.format, Some(OutputFormat::Unittest));
        assert_eq!((parsed.passed, parsed.failed, parsed.skipped), (1, 1, 1));
    }

    #[test]
    fn go_output_is_prefixed_with_the_package() {
        let text = "=== RUN   TestDrain\n--- PASS: TestDrain (0.00s)\n=== RUN   TestRefresh\n    --- FAIL: TestRefresh/sub (0.00s)\n--- FAIL: TestRefresh (0.00s)\nFAIL\nFAIL\texample.invalid/pool\t0.004s\n";
        let parsed = parse(text);
        assert_eq!(parsed.format, Some(OutputFormat::GoTest));
        assert_eq!(status(&parsed, "example.invalid/pool :: TestDrain"), Some(TestStatus::Passed));
        assert_eq!(
            status(&parsed, "example.invalid/pool :: TestRefresh"),
            Some(TestStatus::Failed)
        );
        assert_eq!(parsed.failed, 2);
    }

    #[test]
    fn tap_subtests_report_leaves_and_not_their_parents() {
        let text = "TAP version 13\n# Subtest: pool\n    # Subtest: drains\n    ok 1 - drains\n      ---\n      duration_ms: 0.4\n      ...\n    # Subtest: refreshes\n    not ok 2 - refreshes\n    1..2\nnot ok 1 - pool\n1..1\n# tests 2\n# pass 1\n# fail 1\n";
        let parsed = parse(text);
        assert_eq!(parsed.format, Some(OutputFormat::Tap));
        assert_eq!(status(&parsed, "pool > drains"), Some(TestStatus::Passed));
        assert_eq!(status(&parsed, "pool > refreshes"), Some(TestStatus::Failed));
        assert_eq!(parsed.tests.len(), 2, "{:?}", parsed.tests);
    }

    #[test]
    fn spec_reporter_output_skips_suite_lines() {
        let text = "▶ pool\n  ✔ drains (0.5ms)\n  ✖ refreshes (1.1ms)\n✖ pool (3.2ms)\n";
        let parsed = parse(text);
        assert_eq!(parsed.format, Some(OutputFormat::Spec));
        assert_eq!(parsed.tests.len(), 2, "{:?}", parsed.tests);
        assert_eq!(status(&parsed, "refreshes"), Some(TestStatus::Failed));
    }

    #[test]
    fn maven_summaries_give_counts_but_no_per_test_list() {
        let text = "[INFO] Results:\n[INFO] \n[ERROR] Tests run: 5, Failures: 1, Errors: 1, Skipped: 1\n[INFO] BUILD FAILURE\n";
        let parsed = parse(text);
        assert_eq!(parsed.format, Some(OutputFormat::JunitSummary));
        assert!(!parsed.per_test);
        assert_eq!((parsed.passed, parsed.failed, parsed.skipped), (2, 2, 1));
    }

    #[test]
    fn unrecognized_output_stays_unrecognized() {
        let parsed = parse("hello\nworld\nrandom text\n");
        assert!(!parsed.recognized());
        assert_eq!(parsed.tests.len(), 0);
        assert!(!parse("").recognized());
    }

    #[test]
    fn a_failure_wins_over_a_pass_of_the_same_test() {
        let text = "tests/test_a.py::test_x PASSED\ntests/test_a.py::test_x ERROR\n";
        let parsed = parse(text);
        assert_eq!(parsed.tests.len(), 1);
        assert_eq!(parsed.tests[0].status, TestStatus::Failed);
    }

    #[test]
    fn hostile_output_is_handled_in_bounded_time() {
        let started = std::time::Instant::now();
        let long = format!("test {} ... ok\n", "x".repeat(200_000));
        let _ = parse(&long);
        let _ = parse(&"ok 1 - ".repeat(50_000));
        let _ = parse(&"✔ ".repeat(50_000));
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
    }
}
