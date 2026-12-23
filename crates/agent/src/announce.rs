use std::collections::BTreeMap;

use sysora_observers::{Domain, Finding, Phase, Severity, Subject};
use sysora_telemetry::Timestamp;

use crate::{Change, Level};

pub(crate) const OBSERVER: &str = "governor";
pub(crate) const RULE: &str = "agent.governor_level";
pub(crate) const RELOAD_OBSERVER: &str = "reload";
pub(crate) const RELOAD_RULE: &str = "agent.reload_failed";
const RELOAD_METRIC: &str = "agent.reload_failures_total";

pub(crate) fn reload_finding(phase: Phase, at: Timestamp, error: Option<&str>) -> Finding {
    let (severity, summary) = match (phase, error) {
        (Phase::Cleared, _) | (_, None) => {
            (Severity::Info, "The configuration was reloaded".to_owned())
        }
        (_, Some(error)) => (
            Severity::Warning,
            format!(
                "The configuration was not reloaded and the agent keeps running on the previous one: {error}"
            ),
        ),
    };
    Finding {
        at,
        observer: RELOAD_OBSERVER.to_owned(),
        rule: RELOAD_RULE.to_owned(),
        domain: Domain::Agent,
        severity,
        phase,
        subject: Subject { metric: RELOAD_METRIC.to_owned(), labels: BTreeMap::new() },
        summary,
        evidence: BTreeMap::new(),
        windows: Vec::new(),
    }
}

pub(crate) fn finding_of(change: &Change) -> Finding {
    let phase = match (change.from, change.to) {
        (_, Level::Normal) => Phase::Cleared,
        (Level::Normal, _) => Phase::Raised,
        _ => Phase::Updated,
    };
    let severity = match change.to {
        Level::Normal => Severity::Info,
        Level::Conserve | Level::Minimal => Severity::Warning,
        Level::Safe => Severity::Critical,
    };
    let mut evidence = BTreeMap::from([
        ("level".to_owned(), f64::from(change.to.number())),
        ("previous_level".to_owned(), f64::from(change.from.number())),
    ]);
    if let Some(window) = &change.window {
        evidence.insert("window_rounds".to_owned(), f64::from(window.rounds));
        evidence.insert("round_ratio".to_owned(), window.round_ratio);
        evidence.insert("queue_fill".to_owned(), window.queue_fill);
        if let Some(ratio) = window.cpu_ratio {
            evidence.insert("cpu_ratio".to_owned(), ratio);
        }
        if let Some(ratio) = window.memory_ratio {
            evidence.insert("memory_ratio".to_owned(), ratio);
        }
    }
    Finding {
        at: change.at,
        observer: OBSERVER.to_owned(),
        rule: RULE.to_owned(),
        domain: Domain::Agent,
        severity,
        phase,
        subject: Subject { metric: RULE.to_owned(), labels: BTreeMap::new() },
        summary: format!(
            "The agent moved from the {} level to the {} level: {}",
            change.from, change.to, change.reason
        ),
        evidence,
        windows: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use sysora_observers::{Domain, Phase, Severity};
    use sysora_telemetry::Timestamp;

    use super::{OBSERVER, RELOAD_OBSERVER, RELOAD_RULE, RULE, finding_of, reload_finding};
    use crate::{Change, Level, Pressure, WindowSummary};

    fn window() -> WindowSummary {
        WindowSummary {
            rounds: 6,
            cpu_percent: Some(0.9),
            rss_bytes: Some(1_000),
            mean_round_micros: 500,
            queue_fill: 0.1,
            cpu_ratio: Some(0.9),
            memory_ratio: None,
            round_ratio: 0.01,
            worst: Pressure::Cpu,
            worst_ratio: 0.9,
        }
    }

    fn change(from: Level, to: Level, window: Option<WindowSummary>) -> Change {
        Change {
            at: Timestamp::from_unix_millis(5_000),
            from,
            to,
            reason: "cpu stayed above 80% of its budget".to_owned(),
            window,
        }
    }

    #[test]
    fn a_failed_reload_is_a_warning_that_names_the_reason_and_the_next_success_clears_it() {
        let at = Timestamp::from_unix_millis(7_000);
        let raised = reload_finding(Phase::Raised, at, Some("unknown field `speed`"));
        assert_eq!(raised.severity, Severity::Warning);
        assert_eq!(raised.domain, Domain::Agent);
        assert_eq!(raised.observer, RELOAD_OBSERVER);
        assert_eq!(raised.rule, RELOAD_RULE);
        assert_eq!(raised.subject.metric, "agent.reload_failures_total");
        assert!(raised.summary.contains("unknown field `speed`"), "{}", raised.summary);
        assert!(raised.summary.contains("keeps running on the previous one"));
        let updated = reload_finding(Phase::Updated, at, Some("another reason"));
        assert_eq!(updated.id(), raised.id());
        let cleared = reload_finding(Phase::Cleared, at, None);
        assert_eq!(cleared.id(), raised.id());
        assert_eq!(cleared.severity, Severity::Info);
        assert_eq!(cleared.phase, Phase::Cleared);
    }

    #[test]
    fn leaving_normal_raises_a_warning_in_the_agent_domain() {
        let finding = finding_of(&change(Level::Normal, Level::Conserve, Some(window())));
        assert_eq!(finding.phase, Phase::Raised);
        assert_eq!(finding.severity, Severity::Warning);
        assert_eq!(finding.domain, Domain::Agent);
        assert_eq!(finding.observer, OBSERVER);
        assert_eq!(finding.rule, RULE);
        assert_eq!(finding.subject.metric, "agent.governor_level");
        assert!(finding.summary.contains("from the normal level to the conserve level"));
        assert!(finding.summary.contains("cpu stayed above 80% of its budget"));
    }

    #[test]
    fn moving_between_degraded_levels_updates_the_same_finding() {
        let raised = finding_of(&change(Level::Normal, Level::Conserve, None));
        let updated = finding_of(&change(Level::Conserve, Level::Minimal, None));
        assert_eq!(updated.phase, Phase::Updated);
        assert_eq!(updated.id(), raised.id());
    }

    #[test]
    fn reaching_the_safe_level_is_critical() {
        let finding = finding_of(&change(Level::Minimal, Level::Safe, None));
        assert_eq!(finding.severity, Severity::Critical);
        assert_eq!(finding.phase, Phase::Updated);
    }

    #[test]
    fn returning_to_normal_clears_the_finding_even_from_a_deep_level() {
        let raised = finding_of(&change(Level::Normal, Level::Minimal, None));
        for from in [Level::Conserve, Level::Minimal, Level::Safe] {
            let cleared = finding_of(&change(from, Level::Normal, None));
            assert_eq!(cleared.phase, Phase::Cleared);
            assert_eq!(cleared.id(), raised.id());
        }
    }

    #[test]
    fn the_evidence_carries_the_levels_and_only_the_ratios_that_were_measured() {
        let finding = finding_of(&change(Level::Normal, Level::Conserve, Some(window())));
        assert_eq!(finding.evidence["level"], 1.0);
        assert_eq!(finding.evidence["previous_level"], 0.0);
        assert!((finding.evidence["cpu_ratio"] - 0.9).abs() < 1e-12);
        assert!(!finding.evidence.contains_key("memory_ratio"));
        let bare = finding_of(&change(Level::Normal, Level::Conserve, None));
        assert!(!bare.evidence.contains_key("cpu_ratio"));
    }
}
