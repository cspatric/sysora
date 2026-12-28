use sysora_observers::trend::DEFAULT_SERIES;
use sysora_telemetry::{Labels, Unit};
use thiserror::Error;

pub(super) const MAX_PATTERNS: usize = 32;
pub(super) const MAX_MOUNTS: usize = 32;
pub(super) const MAX_PATTERN_BYTES: usize = 128;

const MOUNT_LABEL: &str = "mount";

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SelectError {
    #[error("a series pattern is empty")]
    EmptyPattern,
    #[error("the series pattern {pattern:?} is longer than {MAX_PATTERN_BYTES} bytes")]
    LongPattern { pattern: String },
    #[error(
        "the series pattern {pattern:?} holds a character that a metric name does not have, use letters, digits, '_', '.' and '*'"
    )]
    BadPattern { pattern: String },
    #[error("at most {MAX_PATTERNS} series patterns are accepted")]
    TooManyPatterns,
    #[error("a mount is empty")]
    EmptyMount,
    #[error("at most {MAX_MOUNTS} mounts are accepted")]
    TooManyMounts,
    #[error("the limit {text:?} is not a finite number")]
    BadLimit { text: String },
    #[error(
        "the limit {text:?} has a unit that does not fit {metric}, which is measured in {unit}"
    )]
    LimitUnit { text: String, metric: String, unit: &'static str },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Pattern {
    text: String,
}

impl Pattern {
    fn parse(text: &str) -> Result<Self, SelectError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(SelectError::EmptyPattern);
        }
        if text.len() > MAX_PATTERN_BYTES {
            return Err(SelectError::LongPattern { pattern: text.to_owned() });
        }
        let allowed = |character: char| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '.' | '*')
        };
        if !text.chars().all(allowed) {
            return Err(SelectError::BadPattern { pattern: text.to_owned() });
        }
        Ok(Self { text: text.to_owned() })
    }

    pub(super) fn text(&self) -> &str {
        &self.text
    }

    pub(super) fn matches(&self, name: &str) -> bool {
        glob(self.text.as_bytes(), name.as_bytes())
    }

    pub(super) fn prefix(&self) -> &str {
        self.text.split('*').next().unwrap_or_default()
    }
}

fn glob(pattern: &[u8], name: &[u8]) -> bool {
    let mut at_pattern = 0;
    let mut at_name = 0;
    let mut resume: Option<(usize, usize)> = None;
    while let Some(&byte) = name.get(at_name) {
        match pattern.get(at_pattern) {
            Some(b'*') => {
                resume = Some((at_pattern, at_name));
                at_pattern += 1;
            }
            Some(&literal) if literal == byte => {
                at_pattern += 1;
                at_name += 1;
            }
            _ => {
                let Some((star, from)) = resume else { return false };
                at_pattern = star + 1;
                at_name = from + 1;
                resume = Some((star, from + 1));
            }
        }
    }
    pattern.get(at_pattern..).is_some_and(|rest| rest.iter().all(|&byte| byte == b'*'))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Selection {
    patterns: Vec<Pattern>,
    mounts: Vec<String>,
}

impl Selection {
    pub(super) fn new(patterns: &[String], mounts: &[String]) -> Result<Self, SelectError> {
        if patterns.len() > MAX_PATTERNS {
            return Err(SelectError::TooManyPatterns);
        }
        if mounts.len() > MAX_MOUNTS {
            return Err(SelectError::TooManyMounts);
        }
        let parsed: Result<Vec<Pattern>, SelectError> = if patterns.is_empty() {
            DEFAULT_SERIES.iter().map(|name| Pattern::parse(name)).collect()
        } else {
            patterns.iter().map(|text| Pattern::parse(text)).collect()
        };
        let patterns = parsed?;
        let mounts = mounts
            .iter()
            .map(|mount| match mount.trim() {
                "" => Err(SelectError::EmptyMount),
                trimmed => Ok(trimmed.to_owned()),
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { patterns, mounts })
    }

    pub(super) fn patterns(&self) -> &[Pattern] {
        &self.patterns
    }

    pub(super) fn named(&self, name: &str, hits: &mut Vec<usize>) {
        hits.clear();
        hits.extend(
            self.patterns
                .iter()
                .enumerate()
                .filter(|(_, pattern)| pattern.matches(name))
                .map(|(index, _)| index),
        );
    }

    pub(super) fn allows(&self, labels: &Labels) -> bool {
        match labels.get(MOUNT_LABEL) {
            Some(mount) if !self.mounts.is_empty() => {
                self.mounts.iter().any(|wanted| wanted == mount)
            }
            _ => true,
        }
    }

    pub(super) fn mounts(&self) -> &[String] {
        &self.mounts
    }
}

pub(super) fn parse_limit(text: &str, metric: &str, unit: Unit) -> Result<f64, SelectError> {
    let trimmed = text.trim();
    let bad = || SelectError::BadLimit { text: text.to_owned() };
    if let Ok(value) = trimmed.parse::<f64>() {
        return value.is_finite().then_some(value).ok_or_else(bad);
    }
    let split = trimmed
        .find(|character: char| character.is_ascii_alphabetic() || character == '%')
        .filter(|index| *index > 0)
        .ok_or_else(bad)?;
    let (number, suffix) = trimmed.split_at(split);
    let value: f64 = number.trim().parse().map_err(|_| bad())?;
    let scale =
        scale_of(&suffix.to_ascii_lowercase(), unit).ok_or_else(|| SelectError::LimitUnit {
            text: text.to_owned(),
            metric: metric.to_owned(),
            unit: unit.as_str(),
        })?;
    let scaled = value * scale;
    scaled.is_finite().then_some(scaled).ok_or_else(bad)
}

fn scale_of(suffix: &str, unit: Unit) -> Option<f64> {
    match (unit, suffix) {
        (Unit::Bytes, "b") | (Unit::Percent, "%") => Some(1.0),
        (Unit::Bytes, "kb") => Some(1e3),
        (Unit::Bytes, "mb") => Some(1e6),
        (Unit::Bytes, "gb") => Some(1e9),
        (Unit::Bytes, "tb") => Some(1e12),
        (Unit::Bytes, "kib") => Some(1_024.0),
        (Unit::Bytes, "mib") => Some(1_048_576.0),
        (Unit::Bytes, "gib") => Some(1_073_741_824.0),
        (Unit::Bytes, "tib") => Some(1_099_511_627_776.0),
        (Unit::Ratio, "%") => Some(0.01),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::{Labels, Unit};

    use super::{
        MAX_MOUNTS, MAX_PATTERN_BYTES, MAX_PATTERNS, Pattern, SelectError, Selection, parse_limit,
    };

    fn hits_of(selection: &Selection, name: &str) -> Vec<usize> {
        let mut hits = Vec::new();
        selection.named(name, &mut hits);
        hits
    }

    fn texts(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn without_patterns_the_series_that_can_run_out_are_selected() {
        let selection = Selection::new(&[], &[]).unwrap();
        let names: Vec<&str> = selection.patterns().iter().map(Pattern::text).collect();
        assert!(names.contains(&"fs.avail_bytes") && names.contains(&"mem.available_bytes"));
        assert_eq!(hits_of(&selection, "fs.avail_bytes").len(), 1);
        assert_eq!(hits_of(&selection, "cpu.usage_percent").len(), 0);
    }

    #[test]
    fn a_star_matches_any_run_of_characters_and_nothing_else_is_special() {
        let selection =
            Selection::new(&texts(&["fs.*", "*_percent", "mem.available_bytes"]), &[]).unwrap();
        let hits = |name: &str| hits_of(&selection, name);
        assert_eq!(hits("fs.avail_bytes"), [0]);
        assert_eq!(hits("fs.used_percent"), [0, 1]);
        assert_eq!(hits("cpu.usage_percent"), [1]);
        assert_eq!(hits("mem.available_bytes"), [2]);
        assert_eq!(hits("mem.available_bytes.extra"), Vec::<usize>::new());
        assert_eq!(hits("fs."), [0]);
    }

    #[test]
    fn a_pattern_that_is_not_a_metric_name_is_refused() {
        assert_eq!(Selection::new(&texts(&["  "]), &[]), Err(SelectError::EmptyPattern));
        for bad in ["fs avail", "fs/avail", "fs.{mount}", "fs.\navail", "é"] {
            assert!(
                matches!(Selection::new(&texts(&[bad]), &[]), Err(SelectError::BadPattern { .. })),
                "{bad:?}"
            );
        }
        let long = "a".repeat(MAX_PATTERN_BYTES + 1);
        assert!(matches!(Selection::new(&[long], &[]), Err(SelectError::LongPattern { .. })));
    }

    #[test]
    fn the_number_of_patterns_and_mounts_is_bounded() {
        let many: Vec<String> = (0..=MAX_PATTERNS).map(|index| format!("m{index}")).collect();
        assert_eq!(Selection::new(&many, &[]), Err(SelectError::TooManyPatterns));
        let mounts: Vec<String> = (0..=MAX_MOUNTS).map(|index| format!("/m{index}")).collect();
        assert_eq!(Selection::new(&[], &mounts), Err(SelectError::TooManyMounts));
        assert_eq!(Selection::new(&[], &texts(&[" "])), Err(SelectError::EmptyMount));
    }

    #[test]
    fn a_mount_filter_keeps_labeled_series_of_those_mounts_and_leaves_the_rest() {
        let selection = Selection::new(&[], &texts(&["/var"])).unwrap();
        assert!(selection.allows(&Labels::single("mount", "/var")));
        assert!(!selection.allows(&Labels::single("mount", "/")));
        assert!(selection.allows(&Labels::new()));
        assert!(selection.allows(&Labels::single("cgroup", "a")));
        let open = Selection::new(&[], &[]).unwrap();
        assert!(open.allows(&Labels::single("mount", "/")));
    }

    #[test]
    fn limits_take_the_unit_of_the_metric() {
        let bytes = |text: &str| parse_limit(text, "fs.avail_bytes", Unit::Bytes);
        assert_eq!(bytes("0"), Ok(0.0));
        assert_eq!(bytes("1500"), Ok(1_500.0));
        assert_eq!(bytes("5GiB"), Ok(5.0 * 1_073_741_824.0));
        assert_eq!(bytes("2 MB"), Ok(2e6));
        assert_eq!(bytes("1.5kib"), Ok(1_536.0));
        assert_eq!(bytes("1e3"), Ok(1_000.0));
        let percent = |text: &str| parse_limit(text, "fs.used_percent", Unit::Percent);
        assert_eq!(percent("90%"), Ok(90.0));
        assert_eq!(percent("90"), Ok(90.0));
        assert_eq!(parse_limit("90%", "x", Unit::Ratio), Ok(0.9));
    }

    #[test]
    fn a_limit_that_is_not_a_number_or_has_the_wrong_unit_is_refused() {
        for bad in ["", "abc", "GiB", "nan", "inf", "1e999", "5 GiB GiB"] {
            assert!(
                matches!(
                    parse_limit(bad, "fs.avail_bytes", Unit::Bytes),
                    Err(SelectError::BadLimit { .. } | SelectError::LimitUnit { .. })
                ),
                "{bad:?}"
            );
        }
        assert!(matches!(
            parse_limit("5GiB", "fs.used_percent", Unit::Percent),
            Err(SelectError::LimitUnit { unit: "percent", .. })
        ));
        assert!(matches!(
            parse_limit("90%", "fs.avail_bytes", Unit::Bytes),
            Err(SelectError::LimitUnit { .. })
        ));
        assert!(matches!(
            parse_limit("3s", "kernel.tasks", Unit::Count),
            Err(SelectError::LimitUnit { .. })
        ));
    }
}
