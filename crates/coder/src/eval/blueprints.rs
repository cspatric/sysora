use serde::Serialize;

pub type Files = &'static [(&'static str, &'static str)];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stack {
    Rust,
    Python,
    JavaScript,
}

impl Stack {
    pub const ALL: [Self; 3] = [Self::Rust, Self::Python, Self::JavaScript];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Python => "python",
            Self::JavaScript => "javascript",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Window,
    Limits,
}

impl Kind {
    pub const ALL: [Self; 2] = [Self::Window, Self::Limits];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Window => "window",
            Self::Limits => "limits",
        }
    }

    pub const fn defect_is_last(self) -> bool {
        matches!(self, Self::Window)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Defect {
    pub culprit: &'static str,
    pub broken: &'static str,
    pub hidden: Files,
    pub incident: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct Blueprint {
    pub base: Files,
    pub unrelated: Files,
    pub window: Defect,
    pub limits: Defect,
}

impl Blueprint {
    pub const fn defect(&self, kind: Kind) -> &Defect {
        match kind {
            Kind::Window => &self.window,
            Kind::Limits => &self.limits,
        }
    }
}

pub const fn blueprint(stack: Stack) -> &'static Blueprint {
    match stack {
        Stack::Rust => &RUST,
        Stack::Python => &PYTHON,
        Stack::JavaScript => &JAVASCRIPT,
    }
}

const RUST: Blueprint = Blueprint {
    base: &[
        (
            "Cargo.toml",
            r#"[package]
name = "stats"
version = "0.1.0"
edition = "2021"

[lib]
path = "src/lib.rs"
"#,
        ),
        ("src/lib.rs", "pub mod limits;\npub mod window;\n"),
        (
            "src/window.rs",
            r"pub fn window_total(values: &[u32], window: usize) -> u32 {
    if window == 0 {
        return 0;
    }
    let start = values.len().saturating_sub(window);
    values[start..].iter().sum()
}
",
        ),
        (
            "src/limits.rs",
            r"pub fn within(value: i64, low: i64, high: i64) -> bool {
    value >= low && value <= high
}
",
        ),
        (
            "tests/window.rs",
            r"use stats::window::window_total;

#[test]
fn empty_samples_total_zero() {
    assert_eq!(window_total(&[], 3), 0);
}

#[test]
fn a_window_of_zero_totals_zero() {
    assert_eq!(window_total(&[4, 5], 0), 0);
}
",
        ),
        (
            "tests/limits.rs",
            r"use stats::limits::within;

#[test]
fn a_value_inside_the_range() {
    assert!(within(5, 0, 10));
}

#[test]
fn a_value_below_the_range() {
    assert!(!within(-1, 0, 10));
}

#[test]
fn a_value_above_the_range() {
    assert!(!within(11, 0, 10));
}
",
        ),
    ],
    unrelated: &[
        ("src/lib.rs", "pub mod format;\npub mod limits;\npub mod window;\n"),
        (
            "src/format.rs",
            r#"pub fn label(name: &str, value: u32) -> String {
    format!("{name}={value}")
}
"#,
        ),
        (
            "tests/format.rs",
            r#"use stats::format::label;

#[test]
fn a_label_joins_the_name_and_the_value() {
    assert_eq!(label("a", 1), "a=1");
}
"#,
        ),
    ],
    window: Defect {
        culprit: "src/window.rs",
        broken: r"pub fn window_total(values: &[u32], window: usize) -> u32 {
    if window == 0 {
        return 0;
    }
    let start = values.len().saturating_sub(window - 1);
    values[start..].iter().sum()
}
",
        hidden: &[(
            "tests/hidden_window.rs",
            r"use stats::window::window_total;

#[test]
fn hidden_the_whole_window_is_counted() {
    assert_eq!(window_total(&[1, 2, 3], 3), 6);
}

#[test]
fn hidden_a_window_of_one_is_the_last_sample() {
    assert_eq!(window_total(&[1, 2, 3], 1), 3);
}

#[test]
fn hidden_older_samples_are_left_out() {
    assert_eq!(window_total(&[1, 2, 3, 4], 2), 7);
}

#[test]
fn hidden_empty_samples_still_total_zero() {
    assert_eq!(window_total(&[], 3), 0);
}
",
        )],
        incident: "error: window_total returned 5 for the samples [1, 2, 3] and a window of 3, the total of the last 3 samples is 6; the totals on the dashboard miss the oldest sample of every window",
    },
    limits: Defect {
        culprit: "src/limits.rs",
        broken: r"pub fn within(value: i64, low: i64, high: i64) -> bool {
    value >= low && value < high
}
",
        hidden: &[(
            "tests/hidden_limits.rs",
            r"use stats::limits::within;

#[test]
fn hidden_the_upper_bound_is_inside() {
    assert!(within(10, 0, 10));
}

#[test]
fn hidden_the_lower_bound_is_inside() {
    assert!(within(0, 0, 10));
}

#[test]
fn hidden_a_value_far_above_is_outside() {
    assert!(!within(1000, 0, 10));
}
",
        )],
        incident: "thread 'main' panicked at src/limits.rs:2:5:\nlimit check failed: 10 is outside 0..=10 although the upper limit is inclusive",
    },
};

const PYTHON: Blueprint = Blueprint {
    base: &[
        ("pyproject.toml", "[project]\nname = \"stats\"\nversion = \"0.1.0\"\n"),
        ("stats/__init__.py", "__all__ = []\n"),
        (
            "stats/window.py",
            r"def window_total(values, window):
    if window <= 0:
        return 0
    return sum(values[-window:])
",
        ),
        (
            "stats/limits.py",
            r"def within(value, low, high):
    return low <= value <= high
",
        ),
        ("tests/__init__.py", "__all__ = []\n"),
        (
            "tests/test_window.py",
            r"import unittest

from stats.window import window_total


class WindowTest(unittest.TestCase):
    def test_empty_samples_total_zero(self):
        self.assertEqual(window_total([], 3), 0)

    def test_a_window_of_zero_totals_zero(self):
        self.assertEqual(window_total([4, 5], 0), 0)
",
        ),
        (
            "tests/test_limits.py",
            r"import unittest

from stats.limits import within


class LimitsTest(unittest.TestCase):
    def test_a_value_inside_the_range(self):
        self.assertTrue(within(5, 0, 10))

    def test_a_value_below_the_range(self):
        self.assertFalse(within(-1, 0, 10))

    def test_a_value_above_the_range(self):
        self.assertFalse(within(11, 0, 10))
",
        ),
    ],
    unrelated: &[
        (
            "stats/format.py",
            r#"def label(name, value):
    return f"{name}={value}"
"#,
        ),
        (
            "tests/test_format.py",
            r#"import unittest

from stats.format import label


class FormatTest(unittest.TestCase):
    def test_a_label_joins_the_name_and_the_value(self):
        self.assertEqual(label("a", 1), "a=1")
"#,
        ),
    ],
    window: Defect {
        culprit: "stats/window.py",
        broken: r"def window_total(values, window):
    if window <= 0:
        return 0
    return sum(values[-window + 1:])
",
        hidden: &[(
            "tests/test_hidden_window.py",
            r"import unittest

from stats.window import window_total


class HiddenWindowTest(unittest.TestCase):
    def test_the_whole_window_is_counted(self):
        self.assertEqual(window_total([1, 2, 3], 3), 6)

    def test_a_window_of_one_is_the_last_sample(self):
        self.assertEqual(window_total([1, 2, 3], 1), 3)

    def test_older_samples_are_left_out(self):
        self.assertEqual(window_total([1, 2, 3, 4], 2), 7)

    def test_empty_samples_still_total_zero(self):
        self.assertEqual(window_total([], 3), 0)
",
        )],
        incident: "error: window_total returned 5 for the samples [1, 2, 3] and a window of 3, the total of the last 3 samples is 6; the totals on the dashboard miss the oldest sample of every window",
    },
    limits: Defect {
        culprit: "stats/limits.py",
        broken: r"def within(value, low, high):
    return low <= value < high
",
        hidden: &[(
            "tests/test_hidden_limits.py",
            r"import unittest

from stats.limits import within


class HiddenLimitsTest(unittest.TestCase):
    def test_the_upper_bound_is_inside(self):
        self.assertTrue(within(10, 0, 10))

    def test_the_lower_bound_is_inside(self):
        self.assertTrue(within(0, 0, 10))

    def test_a_value_far_above_is_outside(self):
        self.assertFalse(within(1000, 0, 10))
",
        )],
        incident: "Traceback (most recent call last):\n  File \"stats/limits.py\", line 2, in within\nAssertionError: 10 is reported outside 0..10 although the upper limit is inclusive",
    },
};

const JAVASCRIPT: Blueprint = Blueprint {
    base: &[
        (
            "package.json",
            "{\n  \"name\": \"stats\",\n  \"version\": \"0.1.0\",\n  \"scripts\": {\n    \"test\": \"node --test\"\n  }\n}\n",
        ),
        (
            "src/window.js",
            r"function windowTotal(values, window) {
  if (window <= 0) {
    return 0;
  }
  return values.slice(-window).reduce((sum, value) => sum + value, 0);
}

module.exports = { windowTotal };
",
        ),
        (
            "src/limits.js",
            r"function within(value, low, high) {
  return value >= low && value <= high;
}

module.exports = { within };
",
        ),
        (
            "test/window.test.js",
            r#"const test = require("node:test");
const assert = require("node:assert");
const { windowTotal } = require("../src/window");

test("empty samples total zero", () => {
  assert.strictEqual(windowTotal([], 3), 0);
});

test("a window of zero totals zero", () => {
  assert.strictEqual(windowTotal([4, 5], 0), 0);
});
"#,
        ),
        (
            "test/limits.test.js",
            r#"const test = require("node:test");
const assert = require("node:assert");
const { within } = require("../src/limits");

test("a value inside the range", () => {
  assert.strictEqual(within(5, 0, 10), true);
});

test("a value below the range", () => {
  assert.strictEqual(within(-1, 0, 10), false);
});

test("a value above the range", () => {
  assert.strictEqual(within(11, 0, 10), false);
});
"#,
        ),
    ],
    unrelated: &[
        (
            "src/format.js",
            r"function label(name, value) {
  return `${name}=${value}`;
}

module.exports = { label };
",
        ),
        (
            "test/format.test.js",
            r#"const test = require("node:test");
const assert = require("node:assert");
const { label } = require("../src/format");

test("a label joins the name and the value", () => {
  assert.strictEqual(label("a", 1), "a=1");
});
"#,
        ),
    ],
    window: Defect {
        culprit: "src/window.js",
        broken: r"function windowTotal(values, window) {
  if (window <= 0) {
    return 0;
  }
  return values.slice(-window + 1).reduce((sum, value) => sum + value, 0);
}

module.exports = { windowTotal };
",
        hidden: &[(
            "test/hidden_window.test.js",
            r#"const test = require("node:test");
const assert = require("node:assert");
const { windowTotal } = require("../src/window");

test("hidden: the whole window is counted", () => {
  assert.strictEqual(windowTotal([1, 2, 3], 3), 6);
});

test("hidden: a window of one is the last sample", () => {
  assert.strictEqual(windowTotal([1, 2, 3], 1), 3);
});

test("hidden: older samples are left out", () => {
  assert.strictEqual(windowTotal([1, 2, 3, 4], 2), 7);
});

test("hidden: empty samples still total zero", () => {
  assert.strictEqual(windowTotal([], 3), 0);
});
"#,
        )],
        incident: "error: windowTotal returned 5 for the samples [1, 2, 3] and a window of 3, the total of the last 3 samples is 6; the totals on the dashboard miss the oldest sample of every window",
    },
    limits: Defect {
        culprit: "src/limits.js",
        broken: r"function within(value, low, high) {
  return value >= low && value < high;
}

module.exports = { within };
",
        hidden: &[(
            "test/hidden_limits.test.js",
            r#"const test = require("node:test");
const assert = require("node:assert");
const { within } = require("../src/limits");

test("hidden: the upper bound is inside", () => {
  assert.strictEqual(within(10, 0, 10), true);
});

test("hidden: the lower bound is inside", () => {
  assert.strictEqual(within(0, 0, 10), true);
});

test("hidden: a value far above is outside", () => {
  assert.strictEqual(within(1000, 0, 10), false);
});
"#,
        )],
        incident: "AssertionError: 10 is reported outside 0..10 although the upper limit is inclusive\n    at within (src/limits.js:2:10)",
    },
};
