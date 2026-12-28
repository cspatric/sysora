use std::collections::BTreeSet;

use serde::Serialize;
use sysora_agent::StatusReport;
use sysora_telemetry::{CapabilityReport, CapabilityState, Timestamp};

use super::select::Pattern;

const COLLECTORS: [(&str, &str); 12] = [
    ("fs.", "filesystem"),
    ("mem.", "memory"),
    ("swap.", "memory"),
    ("cgroup.", "cgroup"),
    ("cpu.", "cpu"),
    ("load.", "load"),
    ("disk.", "disk"),
    ("net.", "network"),
    ("pressure.", "pressure"),
    ("process.", "process"),
    ("vm.", "vmstat"),
    ("kernel.", "limits"),
];

#[derive(Debug, Serialize)]
pub(super) struct Explained {
    pub cause: &'static str,
    pub collector: Option<&'static str>,
    pub capability: Option<&'static str>,
    pub reason: Option<String>,
    pub since: Option<Timestamp>,
    #[serde(skip)]
    pub detail: String,
}

pub(super) struct Context<'a> {
    pub status: Option<&'a StatusReport>,
    pub selected_mounts: &'a [String],
    pub seen_mounts: &'a BTreeSet<String>,
}

pub(super) fn collector_of(pattern: &Pattern) -> Option<&'static str> {
    let prefix = pattern.prefix();
    COLLECTORS.iter().find(|(start, _)| prefix.starts_with(start)).map(|(_, collector)| *collector)
}

const fn cause_of(state: CapabilityState) -> &'static str {
    match state {
        CapabilityState::Unsupported => "collector_unsupported",
        CapabilityState::Denied => "collector_denied",
        CapabilityState::Disabled => "collector_disabled",
        CapabilityState::Stuck => "collector_stuck",
        CapabilityState::Degraded | CapabilityState::Available => "not_recorded",
    }
}

const fn rank(state: CapabilityState) -> u8 {
    match state {
        CapabilityState::Denied => 0,
        CapabilityState::Unsupported => 1,
        CapabilityState::Disabled => 2,
        CapabilityState::Stuck => 3,
        CapabilityState::Degraded => 4,
        CapabilityState::Available => 5,
    }
}

fn signal_name(signal: &str) -> &str {
    signal.split('{').next().unwrap_or_default()
}

fn blocking<'a>(
    status: &'a StatusReport,
    pattern: &Pattern,
    collector: Option<&str>,
) -> Option<&'a CapabilityReport> {
    status
        .capabilities
        .iter()
        .filter(|report| !report.state.provides_data())
        .filter(|report| match &report.signal {
            Some(signal) => pattern.matches(signal_name(signal)),
            None => collector == Some(report.source.as_str()),
        })
        .min_by_key(|report| rank(report.state))
}

fn listed(values: &BTreeSet<String>) -> String {
    values.iter().map(String::as_str).collect::<Vec<_>>().join(", ")
}

pub(super) fn explain(pattern: &Pattern, name_matched: bool, context: &Context<'_>) -> Explained {
    if name_matched {
        return Explained {
            cause: "no_series_on_mounts",
            collector: None,
            capability: None,
            reason: None,
            since: None,
            detail: format!(
                "the trace has {} only for the mounts {}, none of them is among the selected mounts {}",
                pattern.text(),
                listed(context.seen_mounts),
                context.selected_mounts.join(", ")
            ),
        };
    }
    let collector = collector_of(pattern);
    let Some(status) = context.status else {
        return Explained {
            cause: "not_in_trace",
            collector,
            capability: None,
            reason: None,
            since: None,
            detail: format!(
                "the trace holds no samples named {} and there is no status file to say why",
                pattern.text()
            ),
        };
    };
    if let Some(report) = blocking(status, pattern, collector) {
        let reason = report.reason.as_ref().map(ToString::to_string);
        let what = report.signal.as_deref().map_or_else(
            || format!("the {} collector", report.source),
            |signal| format!("{signal} of the {} collector", report.source),
        );
        let why = reason.as_deref().map_or_else(String::new, |reason| format!(": {reason}"));
        return Explained {
            cause: cause_of(report.state),
            collector,
            capability: Some(report.state.as_str()),
            reason,
            since: Some(report.since),
            detail: format!("{what} is {}{why}", report.state),
        };
    }
    let known = status
        .capabilities
        .iter()
        .find(|report| report.signal.is_none() && collector == Some(report.source.as_str()));
    let (capability, detail) = match (collector, known) {
        (Some(name), Some(report)) => (
            Some(report.state.as_str()),
            format!(
                "the {name} collector reports {}, but the trace holds no samples named {}: the recording may predate it, or this host does not produce it",
                report.state,
                pattern.text()
            ),
        ),
        _ => (
            None,
            format!(
                "the trace holds no samples named {} and the status file has no capability that blocks it",
                pattern.text()
            ),
        ),
    };
    Explained {
        cause: "not_in_trace",
        collector,
        capability,
        reason: None,
        since: known.map(|report| report.since),
        detail,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use sysora_telemetry::{CapabilityReport, CapabilityState, Reason, ReasonCode, Timestamp};

    use super::{Context, collector_of, explain};
    use crate::commands::predict::select::Selection;

    fn pattern(text: &str) -> crate::commands::predict::select::Pattern {
        Selection::new(&[text.to_owned()], &[]).unwrap().patterns()[0].clone()
    }

    fn report(
        source: &str,
        signal: Option<&str>,
        state: CapabilityState,
        reason: Option<Reason>,
    ) -> CapabilityReport {
        CapabilityReport {
            source: source.to_owned(),
            signal: signal.map(str::to_owned),
            state,
            reason,
            since: Timestamp::from_unix_millis(1_700_000_000_000),
        }
    }

    #[test]
    fn a_metric_is_traced_to_the_collector_that_produces_it() {
        assert_eq!(collector_of(&pattern("fs.avail_bytes")), Some("filesystem"));
        assert_eq!(collector_of(&pattern("swap.used_percent")), Some("memory"));
        assert_eq!(collector_of(&pattern("kernel.conntrack_percent")), Some("limits"));
        assert_eq!(collector_of(&pattern("cgroup.*")), Some("cgroup"));
        assert_eq!(collector_of(&pattern("*_percent")), None);
        assert_eq!(collector_of(&pattern("custom.metric")), None);
    }

    #[test]
    fn without_a_status_file_the_trace_alone_is_the_explanation() {
        let seen = BTreeSet::new();
        let context = Context { status: None, selected_mounts: &[], seen_mounts: &seen };
        let explained = explain(&pattern("swap.used_percent"), false, &context);
        assert_eq!(explained.cause, "not_in_trace");
        assert_eq!(explained.collector, Some("memory"));
        assert!(explained.detail.contains("no status file"), "{}", explained.detail);
    }

    #[test]
    fn a_name_that_exists_on_other_mounts_says_which() {
        let seen: BTreeSet<String> =
            ["/", "/var"].iter().map(|mount| (*mount).to_owned()).collect();
        let mounts = ["/data".to_owned()];
        let context = Context { status: None, selected_mounts: &mounts, seen_mounts: &seen };
        let explained = explain(&pattern("fs.avail_bytes"), true, &context);
        assert_eq!(explained.cause, "no_series_on_mounts");
        assert!(explained.detail.contains("/, /var") && explained.detail.contains("/data"));
    }

    #[test]
    fn the_worst_capability_that_blocks_the_metric_is_the_reason() {
        let denied = Reason::new(ReasonCode::PermissionDenied, "statfs on /secret");
        let unsupported = Reason::new(ReasonCode::NotPresent, "no cgroup v2");
        let capabilities = vec![
            report(
                "filesystem",
                Some("fs.avail_bytes{mount=\"/secret\"}"),
                CapabilityState::Denied,
                Some(denied),
            ),
            report("cgroup", None, CapabilityState::Unsupported, Some(unsupported)),
            report("memory", None, CapabilityState::Available, None),
        ];
        let status = status_with(capabilities);
        let seen = BTreeSet::new();
        let context = Context { status: Some(&status), selected_mounts: &[], seen_mounts: &seen };
        let filesystem = explain(&pattern("fs.avail_bytes"), false, &context);
        assert_eq!(filesystem.cause, "collector_denied");
        assert_eq!(filesystem.capability, Some("denied"));
        assert!(
            filesystem.detail.contains("permission_denied: statfs on /secret"),
            "{}",
            filesystem.detail
        );
        let cgroup = explain(&pattern("cgroup.memory_used_percent"), false, &context);
        assert_eq!(cgroup.cause, "collector_unsupported");
        assert_eq!(cgroup.collector, Some("cgroup"));
        assert!(cgroup.detail.contains("no cgroup v2"));
        assert!(cgroup.since.is_some());
    }

    #[test]
    fn an_available_collector_that_left_no_samples_is_not_blamed() {
        let status = status_with(vec![report("memory", None, CapabilityState::Available, None)]);
        let seen = BTreeSet::new();
        let context = Context { status: Some(&status), selected_mounts: &[], seen_mounts: &seen };
        let explained = explain(&pattern("swap.used_percent"), false, &context);
        assert_eq!(explained.cause, "not_in_trace");
        assert_eq!(explained.capability, Some("available"));
        assert!(explained.detail.contains("may predate"), "{}", explained.detail);
        let unknown = explain(&pattern("custom.metric"), false, &context);
        assert_eq!(unknown.capability, None);
        assert!(unknown.detail.contains("no capability that blocks it"));
    }

    fn status_with(capabilities: Vec<CapabilityReport>) -> sysora_agent::StatusReport {
        let host = crate::testing::Host::new();
        let config = host.run_agent(&[(30, 3)]);
        let mut report = sysora_agent::StatusFile::new(&config.status.path).read().unwrap();
        report.capabilities = capabilities;
        report
    }
}
