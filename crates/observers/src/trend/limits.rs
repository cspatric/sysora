use super::settings::Heading;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExhaustionLimit {
    pub metric: &'static str,
    pub limit: f64,
    pub heading: Heading,
}

pub const EXHAUSTION_LIMITS: [ExhaustionLimit; 11] = [
    ExhaustionLimit { metric: "fs.avail_bytes", limit: 0.0, heading: Heading::Falling },
    ExhaustionLimit { metric: "fs.used_percent", limit: 100.0, heading: Heading::Rising },
    ExhaustionLimit { metric: "fs.inodes_used_percent", limit: 100.0, heading: Heading::Rising },
    ExhaustionLimit { metric: "mem.available_bytes", limit: 0.0, heading: Heading::Falling },
    ExhaustionLimit { metric: "mem.used_percent", limit: 100.0, heading: Heading::Rising },
    ExhaustionLimit { metric: "swap.used_percent", limit: 100.0, heading: Heading::Rising },
    ExhaustionLimit {
        metric: "cgroup.memory_used_percent",
        limit: 100.0,
        heading: Heading::Rising,
    },
    ExhaustionLimit { metric: "cgroup.pids_used_percent", limit: 100.0, heading: Heading::Rising },
    ExhaustionLimit { metric: "kernel.tasks_percent", limit: 100.0, heading: Heading::Rising },
    ExhaustionLimit { metric: "kernel.conntrack_percent", limit: 100.0, heading: Heading::Rising },
    ExhaustionLimit {
        metric: "kernel.file_handles_percent",
        limit: 100.0,
        heading: Heading::Rising,
    },
];

pub const DEFAULT_SERIES: [&str; 5] = [
    "fs.avail_bytes",
    "fs.inodes_used_percent",
    "mem.available_bytes",
    "swap.used_percent",
    "cgroup.memory_used_percent",
];

pub fn exhaustion_limit(metric: &str) -> Option<ExhaustionLimit> {
    EXHAUSTION_LIMITS.iter().find(|entry| entry.metric == metric).copied()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{DEFAULT_SERIES, EXHAUSTION_LIMITS, exhaustion_limit};
    use crate::default_forecast_rules;
    use crate::trend::settings::Heading;

    #[test]
    fn every_shipped_forecast_rule_has_the_same_limit_here() {
        for rule in default_forecast_rules() {
            let known = exhaustion_limit(&rule.metric)
                .unwrap_or_else(|| panic!("{} has no limit here", rule.metric));
            assert_eq!(known.limit, rule.limit, "{}", rule.metric);
        }
    }

    #[test]
    fn the_default_series_all_have_a_limit_and_the_table_has_no_duplicates() {
        for metric in DEFAULT_SERIES {
            assert!(exhaustion_limit(metric).is_some(), "{metric}");
        }
        let names: BTreeSet<&str> = EXHAUSTION_LIMITS.iter().map(|entry| entry.metric).collect();
        assert_eq!(names.len(), EXHAUSTION_LIMITS.len());
    }

    #[test]
    fn available_bytes_fall_towards_zero_and_used_percentages_rise_towards_one_hundred() {
        let free = exhaustion_limit("fs.avail_bytes").unwrap();
        assert_eq!((free.limit, free.heading), (0.0, Heading::Falling));
        let used = exhaustion_limit("mem.used_percent").unwrap();
        assert_eq!((used.limit, used.heading), (100.0, Heading::Rising));
        assert_eq!(exhaustion_limit("cpu.usage_percent"), None);
    }
}
