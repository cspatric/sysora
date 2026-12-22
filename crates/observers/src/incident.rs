use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysora_telemetry::Timestamp;

use crate::{Domain, Finding, Phase, Severity, Subject};

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IncidentConfig {
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub cooldown: Duration,
    pub min_severity: Severity,
    pub max_members: usize,
}

impl Default for IncidentConfig {
    fn default() -> Self {
        Self {
            cooldown: Duration::from_secs(120),
            min_severity: Severity::Warning,
            max_members: 64,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IncidentChange {
    Opened,
    Updated,
    Resolved,
}

impl IncidentChange {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Opened => "opened",
            Self::Updated => "updated",
            Self::Resolved => "resolved",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Member {
    pub finding: String,
    pub rule: String,
    #[serde(flatten)]
    pub subject: Subject,
    pub severity: Severity,
    pub summary: String,
    pub since: Timestamp,
    pub cleared_at: Option<Timestamp>,
    #[serde(default = "first_occurrence")]
    pub occurrences: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_raised_at: Option<Timestamp>,
}

const fn first_occurrence() -> u32 {
    1
}

impl Member {
    pub fn is_active(&self) -> bool {
        self.cleared_at.is_none()
    }

    pub fn raised_at(&self) -> Timestamp {
        self.last_raised_at.unwrap_or(self.since)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Incident {
    pub id: String,
    pub domain: Domain,
    pub severity: Severity,
    pub peak_severity: Severity,
    pub opened_at: Timestamp,
    pub updated_at: Timestamp,
    pub resolved_at: Option<Timestamp>,
    pub members: Vec<Member>,
}

impl Incident {
    fn open(at: Timestamp, domain: Domain, severity: Severity) -> Self {
        Self {
            id: format!("{}-{}", domain.as_str(), at.as_unix_millis()),
            domain,
            severity,
            peak_severity: severity,
            opened_at: at,
            updated_at: at,
            resolved_at: None,
            members: Vec::new(),
        }
    }

    pub fn active_members(&self) -> impl Iterator<Item = &Member> {
        self.members.iter().filter(|member| member.is_active())
    }

    pub fn active_count(&self) -> usize {
        self.active_members().count()
    }

    fn upsert(&mut self, finding: &Finding, max_members: usize) -> bool {
        let id = finding.id();
        if let Some(member) = self.members.iter_mut().find(|member| member.finding == id) {
            let returning = member.cleared_at.is_some();
            let changed = member.severity != finding.severity
                || member.summary != finding.summary
                || returning;
            member.severity = finding.severity;
            member.summary.clone_from(&finding.summary);
            member.cleared_at = None;
            if returning {
                member.occurrences = member.occurrences.saturating_add(1);
                member.last_raised_at = Some(finding.at);
            }
            return changed;
        }
        if self.members.len() >= max_members {
            let Some(oldest_cleared) = self.members.iter().position(|member| !member.is_active())
            else {
                return false;
            };
            self.members.remove(oldest_cleared);
        }
        self.members.push(Member {
            finding: id,
            rule: finding.rule.clone(),
            subject: finding.subject.clone(),
            severity: finding.severity,
            summary: finding.summary.clone(),
            since: finding.at,
            cleared_at: None,
            occurrences: first_occurrence(),
            last_raised_at: Some(finding.at),
        });
        true
    }

    fn clear(&mut self, finding: &Finding) -> bool {
        let id = finding.id();
        let Some(member) = self.members.iter_mut().find(|member| member.finding == id) else {
            return false;
        };
        if !member.is_active() {
            return false;
        }
        member.cleared_at = Some(finding.at);
        true
    }

    fn refresh(&mut self, at: Timestamp) {
        if let Some(highest) = self.active_members().map(|member| member.severity).max() {
            self.severity = highest;
            self.peak_severity = self.peak_severity.max(highest);
        }
        self.updated_at = at;
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IncidentEvent {
    pub change: IncidentChange,
    pub incident: Incident,
}

#[derive(Clone, Debug)]
pub struct IncidentTracker {
    config: IncidentConfig,
    open: BTreeMap<Domain, Incident>,
    quiet_since: BTreeMap<Domain, Timestamp>,
}

impl IncidentTracker {
    pub fn new(config: IncidentConfig) -> Self {
        Self { config, open: BTreeMap::new(), quiet_since: BTreeMap::new() }
    }

    pub fn reconfigure(&mut self, config: IncidentConfig) {
        self.config = config;
    }

    pub fn open_incidents(&self) -> impl Iterator<Item = &Incident> {
        self.open.values()
    }

    pub fn open_count(&self) -> usize {
        self.open.len()
    }

    pub fn record(&mut self, at: Timestamp, findings: &[Finding]) -> Vec<IncidentEvent> {
        let mut opened = BTreeSet::new();
        let mut changed = BTreeSet::new();
        for finding in findings {
            let domain = finding.domain;
            match finding.phase {
                Phase::Raised | Phase::Updated => {
                    if finding.severity < self.config.min_severity {
                        continue;
                    }
                    let incident = self.open.entry(domain).or_insert_with(|| {
                        opened.insert(domain);
                        Incident::open(at, domain, finding.severity)
                    });
                    if incident.upsert(finding, self.config.max_members) {
                        changed.insert(domain);
                    }
                    self.quiet_since.remove(&domain);
                }
                Phase::Cleared => {
                    if self.open.get_mut(&domain).is_some_and(|incident| incident.clear(finding)) {
                        changed.insert(domain);
                    }
                }
            }
        }
        let mut events = Vec::new();
        for domain in changed.union(&opened) {
            if let Some(incident) = self.open.get_mut(domain) {
                incident.refresh(at);
                let change = if opened.contains(domain) {
                    IncidentChange::Opened
                } else {
                    IncidentChange::Updated
                };
                events.push(IncidentEvent { change, incident: incident.clone() });
            }
        }
        events.extend(self.resolve_quiet(at));
        events
    }

    fn resolve_quiet(&mut self, at: Timestamp) -> Vec<IncidentEvent> {
        let mut resolved = Vec::new();
        for (domain, incident) in &self.open {
            if incident.active_count() > 0 {
                self.quiet_since.remove(domain);
                continue;
            }
            let since = *self.quiet_since.entry(*domain).or_insert(at);
            if at.duration_since(since) >= self.config.cooldown {
                resolved.push(*domain);
            }
        }
        resolved
            .into_iter()
            .filter_map(|domain| {
                self.quiet_since.remove(&domain);
                let mut incident = self.open.remove(&domain)?;
                incident.resolved_at = Some(at);
                incident.updated_at = at;
                Some(IncidentEvent { change: IncidentChange::Resolved, incident })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::time::Duration;

    use sysora_telemetry::{Labels, SeriesKey, Timestamp};

    use super::{IncidentChange, IncidentConfig, IncidentTracker};
    use crate::{Domain, Finding, Phase, Severity, Subject};

    fn at(seconds: u64) -> Timestamp {
        Timestamp::from_unix_millis(seconds * 1_000)
    }

    #[test]
    fn changes_are_named_as_they_are_serialized() {
        for change in [IncidentChange::Opened, IncidentChange::Updated, IncidentChange::Resolved] {
            assert_eq!(serde_json::to_string(&change).unwrap(), format!("\"{}\"", change.as_str()));
        }
    }

    fn finding(
        domain: Domain,
        rule: &str,
        severity: Severity,
        phase: Phase,
        seconds: u64,
    ) -> Finding {
        Finding {
            at: at(seconds),
            observer: "threshold".to_owned(),
            rule: rule.to_owned(),
            domain,
            severity,
            phase,
            subject: Subject::of(&SeriesKey::new("metric.a", Labels::single("k", "v"))),
            summary: format!("{rule} {severity}"),
            evidence: BTreeMap::new(),
            windows: Vec::new(),
        }
    }

    fn tracker() -> IncidentTracker {
        IncidentTracker::new(IncidentConfig {
            cooldown: Duration::from_secs(60),
            ..IncidentConfig::default()
        })
    }

    #[test]
    fn the_first_finding_of_a_domain_opens_an_incident() {
        let mut tracker = tracker();
        let events = tracker.record(
            at(10),
            &[finding(Domain::Memory, "memory.high", Severity::Warning, Phase::Raised, 10)],
        );
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].change, IncidentChange::Opened);
        assert_eq!(events[0].incident.id, "memory-10000");
        assert_eq!(events[0].incident.severity, Severity::Warning);
        assert_eq!(events[0].incident.members.len(), 1);
        assert_eq!(tracker.open_count(), 1);
    }

    #[test]
    fn related_findings_join_the_open_incident_and_raise_its_severity() {
        let mut tracker = tracker();
        tracker.record(
            at(10),
            &[finding(Domain::Memory, "memory.high", Severity::Warning, Phase::Raised, 10)],
        );
        let events = tracker.record(
            at(20),
            &[finding(Domain::Memory, "memory.oom", Severity::Critical, Phase::Raised, 20)],
        );
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].change, IncidentChange::Updated);
        let incident = &events[0].incident;
        assert_eq!(incident.severity, Severity::Critical);
        assert_eq!(incident.peak_severity, Severity::Critical);
        assert_eq!(incident.members.len(), 2);
        assert_eq!(incident.opened_at, at(10));
        assert_eq!(incident.updated_at, at(20));
    }

    #[test]
    fn different_domains_have_separate_incidents() {
        let mut tracker = tracker();
        let events = tracker.record(
            at(10),
            &[
                finding(Domain::Memory, "memory.high", Severity::Warning, Phase::Raised, 10),
                finding(Domain::Storage, "storage.full", Severity::Critical, Phase::Raised, 10),
            ],
        );
        assert_eq!(events.len(), 2);
        assert_eq!(tracker.open_count(), 2);
    }

    #[test]
    fn an_incident_resolves_after_every_finding_cleared_and_the_cooldown_passed() {
        let mut tracker = tracker();
        tracker.record(
            at(10),
            &[finding(Domain::Memory, "memory.high", Severity::Warning, Phase::Raised, 10)],
        );
        let cleared = tracker.record(
            at(20),
            &[finding(Domain::Memory, "memory.high", Severity::Warning, Phase::Cleared, 20)],
        );
        assert_eq!(cleared.len(), 1);
        assert_eq!(cleared[0].change, IncidentChange::Updated);
        assert_eq!(cleared[0].incident.active_count(), 0);

        assert_eq!(tracker.record(at(50), &[]), Vec::new());
        let resolved = tracker.record(at(80), &[]);
        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0].change, IncidentChange::Resolved);
        assert_eq!(resolved[0].incident.resolved_at, Some(at(80)));
        assert_eq!(tracker.open_count(), 0);
    }

    #[test]
    fn a_new_configuration_applies_to_the_incidents_that_are_already_open() {
        let mut tracker = tracker();
        tracker.record(
            at(10),
            &[finding(Domain::Memory, "memory.high", Severity::Warning, Phase::Raised, 10)],
        );
        tracker.record(
            at(20),
            &[finding(Domain::Memory, "memory.high", Severity::Warning, Phase::Cleared, 20)],
        );
        tracker.reconfigure(IncidentConfig {
            cooldown: Duration::from_secs(10),
            ..IncidentConfig::default()
        });
        assert_eq!(tracker.open_count(), 1);
        let resolved = tracker.record(at(40), &[]);
        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0].change, IncidentChange::Resolved);
    }

    #[test]
    fn a_relapse_inside_the_cooldown_continues_the_same_incident() {
        let mut tracker = tracker();
        tracker.record(
            at(10),
            &[finding(Domain::Memory, "memory.high", Severity::Warning, Phase::Raised, 10)],
        );
        tracker.record(
            at(20),
            &[finding(Domain::Memory, "memory.high", Severity::Warning, Phase::Cleared, 20)],
        );
        let events = tracker.record(
            at(40),
            &[finding(Domain::Memory, "memory.high", Severity::Warning, Phase::Raised, 40)],
        );
        assert_eq!(events[0].change, IncidentChange::Updated);
        assert_eq!(events[0].incident.id, "memory-10000");
        assert_eq!(events[0].incident.active_count(), 1);
        assert_eq!(tracker.record(at(200), &[]).len(), 0);
        assert_eq!(tracker.open_count(), 1);
    }

    #[test]
    fn a_member_that_comes_back_counts_its_occurrences() {
        let mut tracker = tracker();
        let raised = |seconds| {
            finding(Domain::Memory, "memory.oom", Severity::Critical, Phase::Raised, seconds)
        };
        let cleared = |seconds| {
            finding(Domain::Memory, "memory.oom", Severity::Critical, Phase::Cleared, seconds)
        };
        tracker.record(at(10), &[raised(10)]);
        tracker.record(at(20), &[cleared(20)]);
        tracker.record(at(40), &[raised(40)]);
        tracker.record(at(50), &[cleared(50)]);
        let events = tracker.record(at(70), &[raised(70)]);
        let member = &events[0].incident.members[0];
        assert_eq!(events[0].incident.members.len(), 1);
        assert_eq!(member.occurrences, 3);
        assert_eq!(member.since, at(10));
        assert_eq!(member.last_raised_at, Some(at(70)));
        assert_eq!(member.raised_at(), at(70));
        assert_eq!(member.cleared_at, None);
    }

    #[test]
    fn a_member_that_stays_raised_is_counted_once() {
        let mut tracker = tracker();
        tracker.record(
            at(10),
            &[finding(Domain::Memory, "memory.high", Severity::Warning, Phase::Raised, 10)],
        );
        let events = tracker.record(
            at(20),
            &[finding(Domain::Memory, "memory.high", Severity::Critical, Phase::Updated, 20)],
        );
        let member = &events[0].incident.members[0];
        assert_eq!(member.occurrences, 1);
        assert_eq!(member.last_raised_at, Some(at(10)));
    }

    #[test]
    fn a_member_without_the_recurrence_fields_still_loads() {
        let mut tracker = tracker();
        let events = tracker.record(
            at(10),
            &[finding(Domain::Memory, "memory.high", Severity::Warning, Phase::Raised, 10)],
        );
        let mut value = serde_json::to_value(&events[0]).unwrap();
        let member = value["incident"]["members"][0].as_object_mut().unwrap();
        assert!(member.remove("occurrences").is_some());
        assert!(member.remove("last_raised_at").is_some());
        let parsed: super::IncidentEvent = serde_json::from_value(value).unwrap();
        let member = &parsed.incident.members[0];
        assert_eq!(member.occurrences, 1);
        assert_eq!(member.last_raised_at, None);
        assert_eq!(member.raised_at(), member.since);
    }

    #[test]
    fn a_new_incident_starts_after_the_previous_one_resolved() {
        let mut tracker = tracker();
        tracker.record(
            at(10),
            &[finding(Domain::Memory, "memory.high", Severity::Warning, Phase::Raised, 10)],
        );
        tracker.record(
            at(20),
            &[finding(Domain::Memory, "memory.high", Severity::Warning, Phase::Cleared, 20)],
        );
        tracker.record(at(100), &[]);
        let events = tracker.record(
            at(500),
            &[finding(Domain::Memory, "memory.high", Severity::Warning, Phase::Raised, 500)],
        );
        assert_eq!(events[0].change, IncidentChange::Opened);
        assert_eq!(events[0].incident.id, "memory-500000");
    }

    #[test]
    fn findings_below_the_minimum_severity_do_not_open_incidents() {
        let mut tracker = tracker();
        let events = tracker
            .record(at(10), &[finding(Domain::Cpu, "cpu.note", Severity::Info, Phase::Raised, 10)]);
        assert_eq!(events, Vec::new());
        assert_eq!(tracker.open_count(), 0);
    }

    #[test]
    fn clearing_an_unknown_finding_is_ignored() {
        let mut tracker = tracker();
        let events = tracker.record(
            at(10),
            &[finding(Domain::Cpu, "cpu.high", Severity::Warning, Phase::Cleared, 10)],
        );
        assert_eq!(events, Vec::new());
    }

    #[test]
    fn repeating_an_identical_finding_does_not_emit_an_update() {
        let mut tracker = tracker();
        let raised = finding(Domain::Memory, "memory.high", Severity::Warning, Phase::Raised, 10);
        tracker.record(at(10), std::slice::from_ref(&raised));
        assert_eq!(tracker.record(at(20), std::slice::from_ref(&raised)), Vec::new());
    }

    #[test]
    fn the_member_list_is_capped_by_dropping_cleared_members_first() {
        let mut tracker = IncidentTracker::new(IncidentConfig {
            max_members: 2,
            cooldown: Duration::from_secs(600),
            ..IncidentConfig::default()
        });
        tracker.record(
            at(10),
            &[
                finding(Domain::Memory, "a", Severity::Warning, Phase::Raised, 10),
                finding(Domain::Memory, "b", Severity::Warning, Phase::Raised, 10),
            ],
        );
        tracker
            .record(at(20), &[finding(Domain::Memory, "a", Severity::Warning, Phase::Cleared, 20)]);
        tracker
            .record(at(30), &[finding(Domain::Memory, "c", Severity::Warning, Phase::Raised, 30)]);
        let incident = tracker.open_incidents().next().unwrap();
        let rules: Vec<&str> = incident.members.iter().map(|member| member.rule.as_str()).collect();
        assert_eq!(rules, ["b", "c"]);
    }

    #[test]
    fn incidents_round_trip_through_json() {
        let mut tracker = tracker();
        let events = tracker.record(
            at(10),
            &[finding(Domain::Network, "network.drops", Severity::Critical, Phase::Raised, 10)],
        );
        let text = serde_json::to_string(&events[0]).unwrap();
        let parsed: super::IncidentEvent = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed, events[0]);
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(json["change"], "opened");
        assert_eq!(json["incident"]["domain"], "network");
    }
}
