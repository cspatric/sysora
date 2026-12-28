use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Number, Value};
use sysora_tool::path_is_within;
use thiserror::Error;

use crate::resolve::ResolvedPath;

pub const MAX_ENUM_VALUES: usize = 64;
pub const MAX_ENUM_BYTES: usize = 256;
pub const MAX_ROOTS: usize = 16;
pub const MAX_ELEMENTS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Match {
    Yes,
    No,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdicts {
    pub every: Match,
    pub some: Match,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Matcher {
    Equals(Value),
    OneOf(BTreeSet<String>),
    Range { min: Option<Number>, max: Option<Number> },
    PathPrefix(Vec<String>),
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum MatcherError {
    #[error("name exactly one of one_of, equals, min and max, or path_prefix")]
    Family,
    #[error(
        "one_of lists between 1 and {MAX_ENUM_VALUES} values of at most {MAX_ENUM_BYTES} bytes without control characters"
    )]
    Enumeration,
    #[error("equals takes a string, a number or a boolean")]
    Scalar,
    #[error("a range needs finite numbers and a minimum that is not above the maximum")]
    Range,
    #[error("path_prefix lists between 1 and {MAX_ROOTS} absolute paths in normal form")]
    Roots,
}

fn compare(left: &Number, right: &Number) -> Option<Ordering> {
    if let (Some(a), Some(b)) = (left.as_i64(), right.as_i64()) {
        return Some(a.cmp(&b));
    }
    if let (Some(a), Some(b)) = (left.as_u64(), right.as_u64()) {
        return Some(a.cmp(&b));
    }
    if let (Some(a), Some(b)) = (left.as_i64(), right.as_u64()) {
        return Some(if a < 0 { Ordering::Less } else { u64::try_from(a).ok()?.cmp(&b) });
    }
    if let (Some(a), Some(b)) = (left.as_u64(), right.as_i64()) {
        return Some(if b < 0 { Ordering::Greater } else { a.cmp(&u64::try_from(b).ok()?) });
    }
    left.as_f64()?.partial_cmp(&right.as_f64()?)
}

fn finite(number: &Number) -> bool {
    number.as_f64().is_some_and(f64::is_finite)
}

impl Matcher {
    pub fn equals(value: Value) -> Result<Self, MatcherError> {
        match value {
            Value::String(ref text) if text.len() <= MAX_ENUM_BYTES => Ok(Self::Equals(value)),
            Value::Bool(_) => Ok(Self::Equals(value)),
            Value::Number(ref number) if finite(number) => Ok(Self::Equals(value)),
            _ => Err(MatcherError::Scalar),
        }
    }

    pub fn one_of(values: &[String]) -> Result<Self, MatcherError> {
        let sound = !values.is_empty()
            && values.len() <= MAX_ENUM_VALUES
            && values.iter().all(|value| {
                !value.is_empty()
                    && value.len() <= MAX_ENUM_BYTES
                    && !value.chars().any(char::is_control)
            });
        if !sound {
            return Err(MatcherError::Enumeration);
        }
        let set: BTreeSet<String> = values.iter().cloned().collect();
        if set.len() != values.len() {
            return Err(MatcherError::Enumeration);
        }
        Ok(Self::OneOf(set))
    }

    pub fn range(min: Option<Number>, max: Option<Number>) -> Result<Self, MatcherError> {
        if min.is_none() && max.is_none() {
            return Err(MatcherError::Range);
        }
        let sound = min.iter().chain(max.iter()).all(finite);
        let ordered = match (&min, &max) {
            (Some(low), Some(high)) => compare(low, high).is_some_and(Ordering::is_le),
            _ => true,
        };
        if sound && ordered { Ok(Self::Range { min, max }) } else { Err(MatcherError::Range) }
    }

    pub fn path_prefix(roots: Vec<String>) -> Result<Self, MatcherError> {
        let unique: BTreeSet<&String> = roots.iter().collect();
        if roots.is_empty() || roots.len() > MAX_ROOTS || unique.len() != roots.len() {
            return Err(MatcherError::Roots);
        }
        Ok(Self::PathPrefix(roots))
    }

    pub fn is_path(&self) -> bool {
        matches!(self, Self::PathPrefix(_))
    }

    pub fn evaluate(
        &self,
        argument: Option<&Value>,
        canonical: &BTreeMap<String, ResolvedPath>,
    ) -> Verdicts {
        let Some(argument) = argument else {
            return Verdicts { every: Match::No, some: Match::No };
        };
        match argument {
            Value::Array(items) if !matches!(self, Self::Equals(_)) => {
                if items.len() > MAX_ELEMENTS {
                    return Verdicts { every: Match::Unknown, some: Match::Unknown };
                }
                let results: Vec<Match> =
                    items.iter().map(|item| self.element(item, canonical)).collect();
                let every = if results.contains(&Match::No) {
                    Match::No
                } else if results.contains(&Match::Unknown) {
                    Match::Unknown
                } else {
                    Match::Yes
                };
                let some = if results.contains(&Match::Yes) {
                    Match::Yes
                } else if results.contains(&Match::Unknown) {
                    Match::Unknown
                } else {
                    Match::No
                };
                Verdicts { every, some }
            }
            single => {
                let result = self.element(single, canonical);
                Verdicts { every: result, some: result }
            }
        }
    }

    fn element(&self, value: &Value, canonical: &BTreeMap<String, ResolvedPath>) -> Match {
        match self {
            Self::Equals(expected) => {
                if value == expected {
                    Match::Yes
                } else {
                    Match::No
                }
            }
            Self::OneOf(allowed) => match value {
                Value::String(text) if allowed.contains(text) => Match::Yes,
                Value::String(_) => Match::No,
                _ => Match::Unknown,
            },
            Self::Range { min, max } => match value {
                Value::Number(number) => {
                    let above = min
                        .as_ref()
                        .is_none_or(|low| compare(number, low).is_some_and(Ordering::is_ge));
                    let below = max
                        .as_ref()
                        .is_none_or(|high| compare(number, high).is_some_and(Ordering::is_le));
                    if !finite(number) {
                        Match::Unknown
                    } else if above && below {
                        Match::Yes
                    } else {
                        Match::No
                    }
                }
                _ => Match::Unknown,
            },
            Self::PathPrefix(roots) => match value {
                Value::String(text) => match canonical.get(text) {
                    Some(ResolvedPath::Canonical(real)) => {
                        if roots.iter().any(|root| path_is_within(real, root)) {
                            Match::Yes
                        } else {
                            Match::No
                        }
                    }
                    _ => Match::Unknown,
                },
                _ => Match::Unknown,
            },
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Self::Equals(value) => format!("equal to {value}"),
            Self::OneOf(values) => {
                format!("one of {}", values.iter().cloned().collect::<Vec<_>>().join(", "))
            }
            Self::Range { min, max } => match (min, max) {
                (Some(low), Some(high)) => format!("from {low} to {high}"),
                (Some(low), None) => format!("at least {low}"),
                (None, Some(high)) => format!("at most {high}"),
                (None, None) => "any number".to_owned(),
            },
            Self::PathPrefix(roots) => format!("a path under {}", roots.join(", ")),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::{Number, Value, json};

    use super::{Match, Matcher, MatcherError, Verdicts};
    use crate::resolve::ResolvedPath;

    fn number(value: &Value) -> Number {
        value.as_number().unwrap().clone()
    }

    fn evaluate(matcher: &Matcher, argument: Option<&Value>) -> Verdicts {
        matcher.evaluate(argument, &BTreeMap::new())
    }

    fn both(matcher: &Matcher, argument: &Value) -> Match {
        let verdicts = evaluate(matcher, Some(argument));
        assert_eq!(verdicts.every, verdicts.some);
        verdicts.every
    }

    #[test]
    fn an_absent_argument_matches_nothing() {
        let matcher = Matcher::one_of(&["a".to_owned()]).unwrap();
        assert_eq!(evaluate(&matcher, None), Verdicts { every: Match::No, some: Match::No });
    }

    #[test]
    fn equals_compares_whole_json_scalars() {
        let text = Matcher::equals(json!("SIGTERM")).unwrap();
        assert_eq!(both(&text, &json!("SIGTERM")), Match::Yes);
        assert_eq!(both(&text, &json!("sigterm")), Match::No);
        assert_eq!(both(&text, &json!(15)), Match::No);
        let flag = Matcher::equals(json!(true)).unwrap();
        assert_eq!(both(&flag, &json!(true)), Match::Yes);
        assert_eq!(both(&flag, &json!(false)), Match::No);
        let integer = Matcher::equals(json!(10)).unwrap();
        assert_eq!(both(&integer, &json!(10)), Match::Yes);
        assert_eq!(both(&integer, &json!(11)), Match::No);
    }

    #[test]
    fn equals_refuses_structures_and_oversized_text() {
        assert_eq!(Matcher::equals(json!({ "a": 1 })), Err(MatcherError::Scalar));
        assert_eq!(Matcher::equals(json!([1])), Err(MatcherError::Scalar));
        assert_eq!(Matcher::equals(Value::Null), Err(MatcherError::Scalar));
        assert_eq!(Matcher::equals(json!("x".repeat(257))), Err(MatcherError::Scalar));
    }

    #[test]
    fn one_of_accepts_only_listed_strings_and_is_unsure_about_other_types() {
        let matcher = Matcher::one_of(&["mem.used".to_owned(), "cpu.usage".to_owned()]).unwrap();
        assert_eq!(both(&matcher, &json!("mem.used")), Match::Yes);
        assert_eq!(both(&matcher, &json!("mem.used ")), Match::No);
        assert_eq!(both(&matcher, &json!("disk")), Match::No);
        assert_eq!(both(&matcher, &json!(5)), Match::Unknown);
        assert_eq!(both(&matcher, &Value::Null), Match::Unknown);
        assert_eq!(both(&matcher, &json!({ "a": 1 })), Match::Unknown);
    }

    #[test]
    fn one_of_is_bounded_and_refuses_duplicates_and_control_characters() {
        assert_eq!(Matcher::one_of(&[]), Err(MatcherError::Enumeration));
        let many: Vec<String> = (0..65).map(|index| format!("v{index}")).collect();
        assert_eq!(Matcher::one_of(&many), Err(MatcherError::Enumeration));
        assert!(Matcher::one_of(&many[..64]).is_ok());
        assert_eq!(
            Matcher::one_of(&["a".to_owned(), "a".to_owned()]),
            Err(MatcherError::Enumeration)
        );
        assert_eq!(Matcher::one_of(&[String::new()]), Err(MatcherError::Enumeration));
        assert_eq!(Matcher::one_of(&["a\nb".to_owned()]), Err(MatcherError::Enumeration));
        assert_eq!(Matcher::one_of(&["x".repeat(257)]), Err(MatcherError::Enumeration));
    }

    #[test]
    fn lists_match_when_every_element_matches_and_apply_when_some_element_does() {
        let matcher = Matcher::one_of(&["a".to_owned(), "b".to_owned()]).unwrap();
        let all_in = evaluate(&matcher, Some(&json!(["a", "b"])));
        assert_eq!(all_in, Verdicts { every: Match::Yes, some: Match::Yes });
        let mixed = evaluate(&matcher, Some(&json!(["a", "z"])));
        assert_eq!(mixed, Verdicts { every: Match::No, some: Match::Yes });
        let none = evaluate(&matcher, Some(&json!(["x", "z"])));
        assert_eq!(none, Verdicts { every: Match::No, some: Match::No });
        let empty = evaluate(&matcher, Some(&json!([])));
        assert_eq!(empty, Verdicts { every: Match::Yes, some: Match::No });
        let odd = evaluate(&matcher, Some(&json!(["a", 5])));
        assert_eq!(odd, Verdicts { every: Match::Unknown, some: Match::Yes });
        let unsure = evaluate(&matcher, Some(&json!([5])));
        assert_eq!(unsure, Verdicts { every: Match::Unknown, some: Match::Unknown });
    }

    #[test]
    fn a_list_is_not_equal_to_a_scalar_and_long_lists_are_unsure() {
        let matcher = Matcher::equals(json!("a")).unwrap();
        assert_eq!(both(&matcher, &json!(["a"])), Match::No);
        let one_of = Matcher::one_of(&["a".to_owned()]).unwrap();
        let long = Value::Array(vec![json!("a"); 65]);
        assert_eq!(
            evaluate(&one_of, Some(&long)),
            Verdicts { every: Match::Unknown, some: Match::Unknown }
        );
    }

    #[test]
    fn ranges_are_inclusive_and_exact_for_integers() {
        let matcher = Matcher::range(Some(number(&json!(1))), Some(number(&json!(3_600)))).unwrap();
        assert_eq!(both(&matcher, &json!(1)), Match::Yes);
        assert_eq!(both(&matcher, &json!(3_600)), Match::Yes);
        assert_eq!(both(&matcher, &json!(0)), Match::No);
        assert_eq!(both(&matcher, &json!(3_601)), Match::No);
        assert_eq!(both(&matcher, &json!(1800.5)), Match::Yes);
        assert_eq!(both(&matcher, &json!(3600.5)), Match::No);
        assert_eq!(both(&matcher, &json!("5")), Match::Unknown);
        assert_eq!(both(&matcher, &json!(true)), Match::Unknown);
    }

    #[test]
    fn open_ended_ranges_and_huge_integers_compare_exactly() {
        let at_least = Matcher::range(Some(number(&json!(10))), None).unwrap();
        assert_eq!(both(&at_least, &json!(u64::MAX)), Match::Yes);
        assert_eq!(both(&at_least, &json!(9)), Match::No);
        assert_eq!(both(&at_least, &json!(i64::MIN)), Match::No);
        let at_most = Matcher::range(None, Some(number(&json!(i64::MAX)))).unwrap();
        assert_eq!(both(&at_most, &json!(u64::MAX)), Match::No);
        assert_eq!(both(&at_most, &json!(i64::MAX)), Match::Yes);
        let narrow = Matcher::range(Some(number(&json!(9_007_199_254_740_993_i64))), None).unwrap();
        assert_eq!(both(&narrow, &json!(9_007_199_254_740_992_i64)), Match::No);
        assert_eq!(both(&narrow, &json!(9_007_199_254_740_993_i64)), Match::Yes);
    }

    #[test]
    fn ranges_refuse_missing_inverted_and_non_finite_bounds() {
        assert_eq!(Matcher::range(None, None), Err(MatcherError::Range));
        assert_eq!(
            Matcher::range(Some(number(&json!(5))), Some(number(&json!(4)))),
            Err(MatcherError::Range)
        );
        assert!(Matcher::range(Some(number(&json!(5))), Some(number(&json!(5)))).is_ok());
        assert_eq!(
            Matcher::range(Some(number(&json!(0.5))), Some(number(&json!(0.25)))),
            Err(MatcherError::Range)
        );
    }

    #[test]
    fn path_prefix_uses_the_canonical_path_and_is_unsure_without_one() {
        let matcher = Matcher::path_prefix(vec!["/var/lib/sysora".to_owned()]).unwrap();
        let mut canonical = BTreeMap::new();
        canonical.insert(
            "/var/lib/sysora/a".to_owned(),
            ResolvedPath::Canonical("/var/lib/sysora/a".to_owned()),
        );
        canonical.insert(
            "/var/lib/sysora/../x".to_owned(),
            ResolvedPath::Canonical("/var/lib/x".to_owned()),
        );
        canonical.insert(
            "/var/lib/sysora/link".to_owned(),
            ResolvedPath::Canonical("/etc/shadow".to_owned()),
        );
        canonical.insert("/broken".to_owned(), ResolvedPath::Unresolvable);
        let verdict = |text: &str| matcher.evaluate(Some(&json!(text)), &canonical).every;
        assert_eq!(verdict("/var/lib/sysora/a"), Match::Yes);
        assert_eq!(verdict("/var/lib/sysora/../x"), Match::No);
        assert_eq!(verdict("/var/lib/sysora/link"), Match::No);
        assert_eq!(verdict("/broken"), Match::Unknown);
        assert_eq!(verdict("/never-resolved"), Match::Unknown);
        assert_eq!(matcher.evaluate(Some(&json!(5)), &canonical).every, Match::Unknown);
    }

    #[test]
    fn path_prefix_covers_components_not_characters() {
        let matcher = Matcher::path_prefix(vec!["/var/lib/sysora".to_owned()]).unwrap();
        let mut canonical = BTreeMap::new();
        canonical
            .insert("sibling".to_owned(), ResolvedPath::Canonical("/var/lib/sysora2/a".to_owned()));
        canonical.insert("same".to_owned(), ResolvedPath::Canonical("/var/lib/sysora".to_owned()));
        assert_eq!(matcher.evaluate(Some(&json!("sibling")), &canonical).every, Match::No);
        assert_eq!(matcher.evaluate(Some(&json!("same")), &canonical).every, Match::Yes);
    }

    #[test]
    fn path_prefix_lists_need_every_path_inside() {
        let matcher = Matcher::path_prefix(vec!["/data".to_owned()]).unwrap();
        let mut canonical = BTreeMap::new();
        canonical.insert("in".to_owned(), ResolvedPath::Canonical("/data/a".to_owned()));
        canonical.insert("out".to_owned(), ResolvedPath::Canonical("/etc/a".to_owned()));
        let verdicts = matcher.evaluate(Some(&json!(["in", "out"])), &canonical);
        assert_eq!(verdicts, Verdicts { every: Match::No, some: Match::Yes });
    }

    #[test]
    fn path_prefix_needs_between_one_and_sixteen_distinct_roots() {
        assert_eq!(Matcher::path_prefix(Vec::new()), Err(MatcherError::Roots));
        let many: Vec<String> = (0..17).map(|index| format!("/r{index}")).collect();
        assert_eq!(Matcher::path_prefix(many.clone()), Err(MatcherError::Roots));
        assert!(Matcher::path_prefix(many[..16].to_vec()).is_ok());
        assert_eq!(
            Matcher::path_prefix(vec!["/a".to_owned(), "/a".to_owned()]),
            Err(MatcherError::Roots)
        );
    }

    #[test]
    fn matchers_describe_themselves_in_words() {
        assert_eq!(Matcher::equals(json!("x")).unwrap().describe(), "equal to \"x\"");
        assert_eq!(
            Matcher::one_of(&["b".to_owned(), "a".to_owned()]).unwrap().describe(),
            "one of a, b"
        );
        assert_eq!(
            Matcher::range(Some(number(&json!(1))), Some(number(&json!(9)))).unwrap().describe(),
            "from 1 to 9"
        );
        assert_eq!(Matcher::range(Some(number(&json!(1))), None).unwrap().describe(), "at least 1");
        assert_eq!(Matcher::range(None, Some(number(&json!(9)))).unwrap().describe(), "at most 9");
        assert_eq!(
            Matcher::path_prefix(vec!["/a".to_owned(), "/b".to_owned()]).unwrap().describe(),
            "a path under /a, /b"
        );
    }
}
