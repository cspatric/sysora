use serde::Serialize;

use crate::measure::{Measurement, Reliability, Verdict};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Fixed,
    StillFailing,
    Regression,
    Flaky,
    NewlyFlaky,
    NowSkipped,
    Unchanged,
    NewPassing,
    NewFailing,
    Removed,
}

impl Change {
    pub fn blocks(self) -> bool {
        matches!(
            self,
            Self::Regression
                | Self::NewlyFlaky
                | Self::NowSkipped
                | Self::NewFailing
                | Self::Removed
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TestChange {
    pub name: String,
    pub change: Change,
    pub before: Option<Verdict>,
    pub after: Option<Verdict>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Comparison {
    pub changes: Vec<TestChange>,
    pub base_failing: usize,
    pub comparable: bool,
    pub note: Option<String>,
}

impl Comparison {
    fn names(&self, wanted: Change) -> Vec<&str> {
        self.changes
            .iter()
            .filter(|found| found.change == wanted)
            .map(|found| found.name.as_str())
            .collect()
    }

    pub fn fixed(&self) -> Vec<&str> {
        self.names(Change::Fixed)
    }

    pub fn still_failing(&self) -> Vec<&str> {
        self.names(Change::StillFailing)
    }

    pub fn new_passing(&self) -> Vec<&str> {
        self.names(Change::NewPassing)
    }

    pub fn blocking(&self) -> Vec<&TestChange> {
        self.changes.iter().filter(|found| found.change.blocks()).collect()
    }
}

fn classify(before: Option<Verdict>, after: Option<Verdict>) -> Change {
    match (before, after) {
        (Some(Verdict::Failing), Some(Verdict::Passing)) => Change::Fixed,
        (Some(Verdict::Failing), Some(Verdict::Failing | Verdict::Skipped)) => Change::StillFailing,
        (Some(Verdict::Failing), Some(Verdict::Flaky)) | (Some(Verdict::Flaky), Some(_)) => {
            Change::Flaky
        }
        (Some(Verdict::Passing), Some(Verdict::Flaky)) => Change::NewlyFlaky,
        (Some(Verdict::Passing), Some(Verdict::Failing)) => Change::Regression,
        (Some(Verdict::Passing), Some(Verdict::Skipped)) => Change::NowSkipped,
        (Some(_), None) => Change::Removed,
        (None, Some(Verdict::Passing)) => Change::NewPassing,
        (None, Some(Verdict::Failing | Verdict::Flaky)) => Change::NewFailing,
        (None, Some(Verdict::Skipped) | None)
        | (Some(Verdict::Skipped), _)
        | (Some(Verdict::Passing), Some(Verdict::Passing)) => Change::Unchanged,
    }
}

pub fn compare(base: &Measurement, patched: &Measurement) -> Comparison {
    let base_failing = base.failing().len();
    let usable = |found: &Measurement| found.reliability != Reliability::Unusable;
    if !usable(base) || !usable(patched) {
        return Comparison {
            changes: Vec::new(),
            base_failing,
            comparable: false,
            note: Some("a measurement has no usable run".to_owned()),
        };
    }
    if base.executed != patched.executed {
        return Comparison {
            changes: Vec::new(),
            base_failing,
            comparable: false,
            note: Some(format!(
                "the base ran {} repetition(s) and the patched tree {}; they must be equal",
                base.executed, patched.executed
            )),
        };
    }
    let mut names: Vec<&String> = base.tests.keys().chain(patched.tests.keys()).collect();
    names.sort();
    names.dedup();
    let changes = names
        .into_iter()
        .map(|name| {
            let before = base.tests.get(name).map(|found| found.verdict);
            let after = patched.tests.get(name).map(|found| found.verdict);
            TestChange { name: name.clone(), change: classify(before, after), before, after }
        })
        .collect();
    Comparison { changes, base_failing, comparable: true, note: None }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{Change, classify, compare};
    use crate::measure::{Measurement, Reliability, TestVerdict, Verdict};

    fn measurement(executed: u32, entries: &[(&str, Verdict)]) -> Measurement {
        let tests: BTreeMap<String, TestVerdict> = entries
            .iter()
            .map(|(name, verdict)| {
                (
                    (*name).to_owned(),
                    TestVerdict { verdict: *verdict, passes: 0, failures: 0, skips: 0 },
                )
            })
            .collect();
        Measurement {
            command_id: "t1".to_owned(),
            requested: executed,
            executed,
            usable: executed,
            seed: 1,
            reliability: Reliability::Complete,
            budget_exhausted: false,
            runs: Vec::new(),
            tests,
            sample: None,
            reason: None,
            total_ms: 0,
        }
    }

    #[test]
    fn every_transition_has_the_documented_meaning() {
        use Verdict::{Failing, Flaky, Passing, Skipped};
        let table = [
            (Some(Failing), Some(Passing), Change::Fixed),
            (Some(Failing), Some(Failing), Change::StillFailing),
            (Some(Failing), Some(Flaky), Change::Flaky),
            (Some(Flaky), Some(Passing), Change::Flaky),
            (Some(Flaky), Some(Failing), Change::Flaky),
            (Some(Flaky), Some(Flaky), Change::Flaky),
            (Some(Passing), Some(Flaky), Change::NewlyFlaky),
            (Some(Passing), Some(Failing), Change::Regression),
            (Some(Passing), Some(Skipped), Change::NowSkipped),
            (Some(Passing), Some(Passing), Change::Unchanged),
            (Some(Skipped), Some(Skipped), Change::Unchanged),
            (Some(Passing), None, Change::Removed),
            (Some(Failing), None, Change::Removed),
            (None, Some(Passing), Change::NewPassing),
            (None, Some(Failing), Change::NewFailing),
            (None, Some(Flaky), Change::NewFailing),
        ];
        for (before, after, expected) in table {
            assert_eq!(classify(before, after), expected, "{before:?} -> {after:?}");
        }
    }

    #[test]
    fn blocking_changes_are_exactly_the_harmful_ones() {
        let harmful = [
            Change::Regression,
            Change::NewlyFlaky,
            Change::NowSkipped,
            Change::NewFailing,
            Change::Removed,
        ];
        let harmless = [
            Change::Fixed,
            Change::StillFailing,
            Change::Flaky,
            Change::Unchanged,
            Change::NewPassing,
        ];
        assert!(harmful.iter().all(|change| change.blocks()));
        assert!(harmless.iter().all(|change| !change.blocks()));
    }

    #[test]
    fn a_fix_a_regression_and_a_new_test_are_told_apart() {
        let base = measurement(
            3,
            &[("a", Verdict::Failing), ("b", Verdict::Passing), ("c", Verdict::Passing)],
        );
        let patched = measurement(
            3,
            &[
                ("a", Verdict::Passing),
                ("b", Verdict::Failing),
                ("c", Verdict::Passing),
                ("d", Verdict::Passing),
            ],
        );
        let found = compare(&base, &patched);
        assert!(found.comparable);
        assert_eq!(found.fixed(), vec!["a"]);
        assert_eq!(found.new_passing(), vec!["d"]);
        assert_eq!(found.blocking().len(), 1);
        assert_eq!(found.blocking()[0].name, "b");
        assert_eq!(found.base_failing, 1);
    }

    #[test]
    fn different_repetition_counts_or_unusable_measurements_cannot_be_compared() {
        let base = measurement(3, &[("a", Verdict::Failing)]);
        let other = measurement(2, &[("a", Verdict::Passing)]);
        let found = compare(&base, &other);
        assert!(!found.comparable);
        assert!(found.note.unwrap().contains("must be equal"));
        let mut broken = measurement(3, &[]);
        broken.reliability = Reliability::Unusable;
        assert!(!compare(&base, &broken).comparable);
        assert!(!compare(&broken, &base).comparable);
    }
}
