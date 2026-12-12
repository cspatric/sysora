use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::{SeriesKey, Timestamp};

pub const DEFAULT_SIGNAL_LIMIT: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityState {
    Available,
    Degraded,
    Unsupported,
    Denied,
    Disabled,
    Stuck,
}

impl CapabilityState {
    pub const ALL: [Self; 6] = [
        Self::Available,
        Self::Degraded,
        Self::Unsupported,
        Self::Denied,
        Self::Disabled,
        Self::Stuck,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Degraded => "degraded",
            Self::Unsupported => "unsupported",
            Self::Denied => "denied",
            Self::Disabled => "disabled",
            Self::Stuck => "stuck",
        }
    }

    pub const fn provides_data(self) -> bool {
        matches!(self, Self::Available | Self::Degraded)
    }
}

impl fmt::Display for CapabilityState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasonCode {
    NotPresent,
    PermissionDenied,
    UndefinedByKernel,
    DisabledByConfiguration,
    DeadlineExceeded,
    Malformed,
    Limited,
    Faulted,
}

impl ReasonCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotPresent => "not_present",
            Self::PermissionDenied => "permission_denied",
            Self::UndefinedByKernel => "undefined_by_kernel",
            Self::DisabledByConfiguration => "disabled_by_configuration",
            Self::DeadlineExceeded => "deadline_exceeded",
            Self::Malformed => "malformed",
            Self::Limited => "limited",
            Self::Faulted => "faulted",
        }
    }
}

impl fmt::Display for ReasonCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Reason {
    pub code: ReasonCode,
    pub detail: String,
}

impl Reason {
    pub fn new(code: ReasonCode, detail: impl Into<String>) -> Self {
        Self { code, detail: detail.into() }
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.detail.is_empty() {
            write!(formatter, "{}", self.code)
        } else {
            write!(formatter, "{}: {}", self.code, self.detail)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityStatus {
    pub state: CapabilityState,
    pub reason: Option<Reason>,
    pub since: Timestamp,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityReport {
    pub source: String,
    pub signal: Option<String>,
    pub state: CapabilityState,
    pub reason: Option<Reason>,
    pub since: Timestamp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Unchanged,
    Declared,
    Transition { from: CapabilityState },
    Refused,
}

impl Change {
    pub const fn is_transition(self) -> bool {
        matches!(self, Self::Declared | Self::Transition { .. })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CapabilityCounts {
    counts: [usize; 6],
}

impl CapabilityCounts {
    pub fn of(&self, state: CapabilityState) -> usize {
        self.counts.get(state as usize).copied().unwrap_or_default()
    }

    pub fn total(&self) -> usize {
        self.counts.iter().sum()
    }

    fn add(&mut self, state: CapabilityState) {
        if let Some(slot) = self.counts.get_mut(state as usize) {
            *slot += 1;
        }
    }
}

#[derive(Clone, Debug)]
struct SignalEntry {
    source: String,
    status: CapabilityStatus,
}

#[derive(Clone, Debug)]
pub struct Capabilities {
    sources: BTreeMap<String, CapabilityStatus>,
    signals: BTreeMap<SeriesKey, SignalEntry>,
    limit: usize,
    refused: u64,
}

impl Default for Capabilities {
    fn default() -> Self {
        Self::new(DEFAULT_SIGNAL_LIMIT)
    }
}

impl Capabilities {
    pub fn new(limit: usize) -> Self {
        Self { sources: BTreeMap::new(), signals: BTreeMap::new(), limit, refused: 0 }
    }

    pub fn set_source(
        &mut self,
        name: &str,
        state: CapabilityState,
        reason: Option<Reason>,
        at: Timestamp,
    ) -> Change {
        if let Some(current) = self.sources.get_mut(name) {
            return refresh(current, state, reason, at);
        }
        if self.sources.len() >= self.limit {
            self.refused += 1;
            return Change::Refused;
        }
        self.sources.insert(name.to_owned(), CapabilityStatus { state, reason, since: at });
        Change::Declared
    }

    pub fn set_signal(
        &mut self,
        key: SeriesKey,
        source: &str,
        state: CapabilityState,
        reason: Option<Reason>,
        at: Timestamp,
    ) -> Change {
        if state == CapabilityState::Available {
            return match self.signals.remove(&key) {
                Some(entry) => Change::Transition { from: entry.status.state },
                None => Change::Unchanged,
            };
        }
        if let Some(entry) = self.signals.get_mut(&key) {
            return refresh(&mut entry.status, state, reason, at);
        }
        if self.signals.len() >= self.limit {
            self.refused += 1;
            return Change::Refused;
        }
        let status = CapabilityStatus { state, reason, since: at };
        self.signals.insert(key, SignalEntry { source: source.to_owned(), status });
        Change::Declared
    }

    pub fn source(&self, name: &str) -> Option<&CapabilityStatus> {
        self.sources.get(name)
    }

    pub fn signal(&self, key: &SeriesKey) -> Option<&CapabilityStatus> {
        self.signals.get(key).map(|entry| &entry.status)
    }

    pub fn state_of(&self, key: &SeriesKey) -> CapabilityState {
        self.signal(key).map_or(CapabilityState::Available, |status| status.state)
    }

    pub fn signals_named<'a>(
        &'a self,
        metric: &'a str,
    ) -> impl Iterator<Item = (&'a SeriesKey, &'a CapabilityStatus)> + 'a {
        self.signals
            .iter()
            .filter(move |(key, _)| key.name() == metric)
            .map(|(key, entry)| (key, &entry.status))
    }

    pub fn sources(&self) -> impl Iterator<Item = (&str, &CapabilityStatus)> {
        self.sources.iter().map(|(name, status)| (name.as_str(), status))
    }

    pub fn signals(&self) -> impl Iterator<Item = (&SeriesKey, &str, &CapabilityStatus)> {
        self.signals.iter().map(|(key, entry)| (key, entry.source.as_str(), &entry.status))
    }

    pub fn source_counts(&self) -> CapabilityCounts {
        let mut counts = CapabilityCounts::default();
        self.sources.values().for_each(|status| counts.add(status.state));
        counts
    }

    pub fn signal_counts(&self) -> CapabilityCounts {
        let mut counts = CapabilityCounts::default();
        self.signals.values().for_each(|entry| counts.add(entry.status.state));
        counts
    }

    pub fn refused(&self) -> u64 {
        self.refused
    }

    pub fn len(&self) -> usize {
        self.sources.len() + self.signals.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sources.is_empty() && self.signals.is_empty()
    }

    pub fn reports(&self) -> Vec<CapabilityReport> {
        let sources = self.sources.iter().map(|(name, status)| CapabilityReport {
            source: name.clone(),
            signal: None,
            state: status.state,
            reason: status.reason.clone(),
            since: status.since,
        });
        let signals = self.signals.iter().map(|(key, entry)| CapabilityReport {
            source: entry.source.clone(),
            signal: Some(key.to_string()),
            state: entry.status.state,
            reason: entry.status.reason.clone(),
            since: entry.status.since,
        });
        sources.chain(signals).collect()
    }
}

fn refresh(
    current: &mut CapabilityStatus,
    state: CapabilityState,
    reason: Option<Reason>,
    at: Timestamp,
) -> Change {
    let from = current.state;
    current.reason = reason;
    if from == state {
        return Change::Unchanged;
    }
    current.state = state;
    current.since = at;
    Change::Transition { from }
}

#[cfg(test)]
mod tests {
    use super::{Capabilities, CapabilityReport, CapabilityState, Change, Reason, ReasonCode};
    use crate::{Labels, SeriesKey, Timestamp};

    fn at(seconds: u64) -> Timestamp {
        Timestamp::from_unix_millis(seconds * 1_000)
    }

    #[test]
    fn every_reason_code_serializes_as_its_name() {
        let codes = [
            ReasonCode::NotPresent,
            ReasonCode::PermissionDenied,
            ReasonCode::UndefinedByKernel,
            ReasonCode::DisabledByConfiguration,
            ReasonCode::DeadlineExceeded,
            ReasonCode::Malformed,
            ReasonCode::Limited,
            ReasonCode::Faulted,
        ];
        for code in codes {
            assert_eq!(serde_json::to_string(&code).unwrap(), format!("\"{}\"", code.as_str()));
            assert_eq!(code.to_string(), code.as_str());
        }
    }

    fn cpu_full() -> SeriesKey {
        SeriesKey::new("pressure.full_avg10", Labels::single("resource", "cpu"))
    }

    fn undefined() -> Reason {
        Reason::new(ReasonCode::UndefinedByKernel, "system-level cpu full is undefined")
    }

    #[test]
    fn a_new_source_is_declared_once_and_later_calls_change_nothing() {
        let mut registry = Capabilities::default();
        let state = CapabilityState::Available;
        assert_eq!(registry.set_source("memory", state, None, at(1)), Change::Declared);
        assert_eq!(registry.set_source("memory", state, None, at(2)), Change::Unchanged);
        assert_eq!(registry.source("memory").unwrap().since, at(1));
    }

    #[test]
    fn a_state_change_is_a_transition_that_restarts_the_clock() {
        let mut registry = Capabilities::default();
        registry.set_source("filesystem", CapabilityState::Available, None, at(1));
        let stuck = Some(Reason::new(ReasonCode::DeadlineExceeded, "statvfs on /mnt/nfs"));
        let change = registry.set_source("filesystem", CapabilityState::Stuck, stuck, at(9));
        assert_eq!(change, Change::Transition { from: CapabilityState::Available });
        let status = registry.source("filesystem").unwrap();
        assert_eq!(status.state, CapabilityState::Stuck);
        assert_eq!(status.since, at(9));
        assert_eq!(status.reason.as_ref().unwrap().code, ReasonCode::DeadlineExceeded);
    }

    #[test]
    fn a_new_reason_for_the_same_state_is_refreshed_without_a_transition() {
        let mut registry = Capabilities::default();
        let first = Some(Reason::new(ReasonCode::Malformed, "line 3"));
        let second = Some(Reason::new(ReasonCode::Malformed, "line 9"));
        registry.set_source("vmstat", CapabilityState::Degraded, first, at(1));
        let change = registry.set_source("vmstat", CapabilityState::Degraded, second, at(5));
        assert_eq!(change, Change::Unchanged);
        let status = registry.source("vmstat").unwrap();
        assert_eq!(status.since, at(1));
        assert_eq!(status.reason.as_ref().unwrap().detail, "line 9");
    }

    #[test]
    fn signals_are_stored_only_while_they_are_not_available() {
        let mut registry = Capabilities::default();
        let change = registry.set_signal(
            cpu_full(),
            "pressure",
            CapabilityState::Unsupported,
            Some(undefined()),
            at(1),
        );
        assert_eq!(change, Change::Declared);
        assert_eq!(registry.state_of(&cpu_full()), CapabilityState::Unsupported);
        assert_eq!(registry.signal_counts().of(CapabilityState::Unsupported), 1);
        let back =
            registry.set_signal(cpu_full(), "pressure", CapabilityState::Available, None, at(2));
        assert_eq!(back, Change::Transition { from: CapabilityState::Unsupported });
        assert!(registry.signal(&cpu_full()).is_none());
        assert_eq!(registry.state_of(&cpu_full()), CapabilityState::Available);
    }

    #[test]
    fn declaring_an_available_signal_that_is_not_stored_changes_nothing() {
        let mut registry = Capabilities::default();
        let change =
            registry.set_signal(cpu_full(), "pressure", CapabilityState::Available, None, at(1));
        assert_eq!(change, Change::Unchanged);
        assert!(registry.is_empty());
    }

    #[test]
    fn the_registry_is_bounded_and_counts_what_it_refuses() {
        let mut registry = Capabilities::new(2);
        for index in 0..4 {
            let key =
                SeriesKey::new("fs.avail_bytes", Labels::single("mount", format!("/m{index}")));
            registry.set_signal(key, "filesystem", CapabilityState::Denied, None, at(1));
        }
        assert_eq!(registry.signals().count(), 2);
        assert_eq!(registry.refused(), 2);
    }

    #[test]
    fn signals_can_be_found_by_metric_name() {
        let mut registry = Capabilities::default();
        registry.set_signal(
            cpu_full(),
            "pressure",
            CapabilityState::Unsupported,
            Some(undefined()),
            at(1),
        );
        let other = SeriesKey::bare("mem.available_bytes");
        registry.set_signal(other, "memory", CapabilityState::Unsupported, None, at(1));
        let found: Vec<_> = registry.signals_named("pressure.full_avg10").collect();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, &cpu_full());
    }

    #[test]
    fn reports_list_sources_first_and_render_signal_keys() {
        let mut registry = Capabilities::default();
        registry.set_signal(
            cpu_full(),
            "pressure",
            CapabilityState::Unsupported,
            Some(undefined()),
            at(3),
        );
        registry.set_source("pressure", CapabilityState::Degraded, None, at(2));
        let reports = registry.reports();
        assert_eq!(reports.len(), 2);
        assert_eq!(reports[0].signal, None);
        assert_eq!(reports[1].signal.as_deref(), Some(r#"pressure.full_avg10{resource="cpu"}"#));
        assert_eq!(reports[1].source, "pressure");
    }

    #[test]
    fn reports_round_trip_through_json() {
        let report = CapabilityReport {
            source: "pressure".to_owned(),
            signal: Some("pressure.full_avg10".to_owned()),
            state: CapabilityState::Unsupported,
            reason: Some(undefined()),
            since: at(7),
        };
        let json = serde_json::to_string(&report).unwrap();
        assert!(json.contains(r#""state":"unsupported""#));
        assert!(json.contains(r#""code":"undefined_by_kernel""#));
        let parsed: CapabilityReport = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, report);
    }

    #[test]
    fn only_available_and_degraded_provide_data() {
        let providing: Vec<_> =
            CapabilityState::ALL.into_iter().filter(|state| state.provides_data()).collect();
        assert_eq!(providing, [CapabilityState::Available, CapabilityState::Degraded]);
    }

    #[test]
    fn state_names_match_their_serialized_form() {
        for state in CapabilityState::ALL {
            assert_eq!(serde_json::to_string(&state).unwrap(), format!("\"{state}\""));
        }
    }
}
