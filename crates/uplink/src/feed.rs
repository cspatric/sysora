use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sysora_agent::{HubConfig, Outbound, Resource, StatusReport};
use sysora_cognition::{CASE_SCHEMA, CaseFile, MAX_CASE_BYTES};
use sysora_protocol::{MAX_BOOT_ID_LEN, MAX_ID_LEN, Record, RecordKind};
use sysora_redact::{EgressPolicy, PrivacySettings, Redactor as TextRedactor, Verdict};
use sysora_telemetry::Timestamp;

use crate::envelope;
use crate::payload::{self, CASE_PROTECTED, STATUS_PROTECTED};
use crate::queue::Item;
use crate::redact::Redactor;
use crate::stats::{Description, LinkState, Shared};

pub const STATUS_SCHEMA: u32 = 1;
pub const CASES_PER_MINUTE: u32 = 60;

const JSON: &str = "application/json";
const MINUTE: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
pub struct FeedSettings {
    pub status_period: Option<Duration>,
    pub cases: bool,
    pub egress_allowed: bool,
    pub max_status_bytes: usize,
    pub max_case_bytes: usize,
    pub cases_per_minute: u32,
    pub text: TextRedactor,
}

impl FeedSettings {
    #[must_use]
    pub fn from_config(
        config: &HubConfig,
        privacy: &PrivacySettings,
        max_record_bytes: usize,
    ) -> Self {
        let egress = privacy.egress().unwrap_or_else(|_| EgressPolicy::closed());
        let egress_allowed = matches!(egress.check_text(&config.address), Ok(Verdict::Allowed(_)));
        Self {
            status_period: config.send_status.then_some(config.status_period),
            cases: config.send_cases,
            egress_allowed,
            max_status_bytes: max_record_bytes,
            max_case_bytes: max_record_bytes.min(MAX_CASE_BYTES),
            cases_per_minute: CASES_PER_MINUTE,
            text: TextRedactor::new(privacy).unwrap_or_default(),
        }
    }

    #[must_use]
    pub fn enabled(&self) -> bool {
        self.status_period.is_some() || self.cases
    }

    pub(crate) fn problem(&self) -> Option<&'static str> {
        if !self.enabled() {
            return None;
        }
        if !self.egress_allowed {
            return Some(
                "the Hub address is not allowed by the egress policy for status snapshots and case files",
            );
        }
        if self.status_period.is_some_and(|period| period.is_zero()) {
            return Some("the status period must not be zero");
        }
        if self.max_status_bytes == 0 || self.max_case_bytes == 0 {
            return Some("the status and case file size limits must not be zero");
        }
        if self.cases && self.cases_per_minute == 0 {
            return Some("the case file rate limit must not be zero");
        }
        None
    }
}

pub struct HubOutbound {
    shared: Arc<Shared>,
    redactor: Arc<dyn Redactor>,
    settings: FeedSettings,
    boot_id: String,
    seq: u64,
    last_status: Option<Instant>,
    recent_cases: VecDeque<Instant>,
}

impl fmt::Debug for HubOutbound {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HubOutbound")
            .field("status", &self.settings.status_period.is_some())
            .field("cases", &self.settings.cases)
            .field("seq", &self.seq)
            .finish_non_exhaustive()
    }
}

impl HubOutbound {
    pub(crate) fn new(
        shared: Arc<Shared>,
        redactor: Arc<dyn Redactor>,
        settings: FeedSettings,
    ) -> Self {
        Self {
            shared,
            redactor,
            settings,
            boot_id: String::new(),
            seq: 0,
            last_status: None,
            recent_cases: VecDeque::new(),
        }
    }

    fn enqueue(
        &mut self,
        kind: RecordKind,
        schema: u32,
        id: String,
        at: Timestamp,
        bytes: Vec<u8>,
    ) -> bool {
        self.seq += 1;
        let at_ms = at.as_unix_millis();
        let record = Record {
            kind,
            schema,
            boot_id: self.boot_id.clone(),
            seq: self.seq,
            at_ms,
            content_type: JSON.to_owned(),
            payload: bytes,
            id,
        };
        let Some(envelope) = envelope::encode(&record) else {
            return false;
        };
        self.shared.queue.push(Item { at_ms, envelope });
        true
    }

    fn case_allowed(&mut self, now: Instant) -> bool {
        while self.recent_cases.front().is_some_and(|at| now.duration_since(*at) >= MINUTE) {
            self.recent_cases.pop_front();
        }
        let limit = usize::try_from(self.settings.cases_per_minute).unwrap_or(usize::MAX);
        if self.recent_cases.len() >= limit {
            return false;
        }
        self.recent_cases.push_back(now);
        true
    }
}

impl Outbound for HubOutbound {
    fn attach(&mut self, boot_id: &str, resource: &Resource) {
        self.boot_id = boot_id.chars().take(MAX_BOOT_ID_LEN).collect();
        self.shared.describe_if_missing(|| Description {
            boot_id: boot_id.to_owned(),
            resource: resource.clone(),
        });
    }

    fn status_due(&mut self, now: Instant) -> bool {
        let Some(period) = self.settings.status_period else {
            return false;
        };
        if self.last_status.is_some_and(|last| now.duration_since(last) < period) {
            return false;
        }
        if self.shared.snapshot().state != LinkState::Connected {
            self.shared.update(|stats| stats.status_skipped += 1);
            return false;
        }
        self.last_status = Some(now);
        true
    }

    fn status(&mut self, report: &StatusReport, at: Timestamp) {
        let mut report = report.clone();
        self.redactor.redact_status(&mut report);
        let built = payload::document(
            &report,
            &self.settings.text,
            self.settings.max_status_bytes,
            STATUS_PROTECTED,
        );
        let Some(built) = built else {
            self.shared.update(|stats| stats.status_oversized += 1);
            return;
        };
        if self.enqueue(RecordKind::Status, STATUS_SCHEMA, String::new(), at, built.bytes) {
            self.shared.update(|stats| stats.status_records += 1);
        } else {
            self.shared.update(|stats| stats.status_skipped += 1);
        }
    }

    fn case_file(&mut self, case: &CaseFile, at: Timestamp) {
        if !self.settings.cases || !self.settings.egress_allowed {
            return;
        }
        if !self.case_allowed(Instant::now()) {
            self.shared.update(|stats| stats.cases_rate_limited += 1);
            return;
        }
        let built = payload::document(
            case,
            &self.settings.text,
            self.settings.max_case_bytes,
            CASE_PROTECTED,
        );
        let id: String = case.id.chars().take(MAX_ID_LEN).collect();
        let Some(built) = built.filter(|_| !id.is_empty()) else {
            self.shared.update(|stats| stats.cases_oversized += 1);
            return;
        };
        if self.enqueue(RecordKind::CaseFile, CASE_SCHEMA, id, at, built.bytes) {
            self.shared.update(|stats| stats.case_records += 1);
        } else {
            self.shared.update(|stats| stats.cases_oversized += 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use sysora_agent::{Agent, Config, ModelsConfig, Outbound, StatusConfig, StatusReport};
    use sysora_cognition::{CASE_SCHEMA, CaseFile, CaseScope, Mechanism, TABLE_VERSION};
    use sysora_host::HostPaths;
    use sysora_observers::{Domain, Incident, Member, Severity, Subject};
    use sysora_protocol::{Record, RecordKind};
    use sysora_telemetry::Timestamp;

    use super::{FeedSettings, HubOutbound};
    use crate::envelope;
    use crate::queue::Queue;
    use crate::redact::{Passthrough, Redactor, Strict};
    use crate::stats::{LinkState, Shared};

    fn report() -> StatusReport {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            paths: HostPaths::under(dir.path()),
            sinks: Vec::new(),
            status: StatusConfig { enabled: false, ..StatusConfig::default() },
            models: ModelsConfig { enabled: false, ..ModelsConfig::default() },
            ..Config::default()
        };
        let mut agent = Agent::new(config).unwrap();
        agent.tick(Timestamp::from_unix_millis(1_700_000_000_000));
        agent.status(Timestamp::from_unix_millis(1_700_000_010_000))
    }

    fn case(id: &str) -> CaseFile {
        CaseFile {
            schema: CASE_SCHEMA,
            id: id.to_owned(),
            opened_at: Timestamp::from_unix_millis(5),
            trigger: "memory".to_owned(),
            policy: "information_gain_per_cost".to_owned(),
            table_version: TABLE_VERSION,
            stop: None,
            leading: Mechanism::Undetermined,
            leading_belief: 0.5,
            hypotheses: Vec::new(),
            evidence: Vec::new(),
            probes: Vec::new(),
            cpu_micros: 1,
            wall_micros: 2,
            limitations: Vec::new(),
            scope: CaseScope::default(),
        }
    }

    fn settings(period: Option<Duration>, cases: bool) -> FeedSettings {
        FeedSettings {
            status_period: period,
            cases,
            egress_allowed: true,
            max_status_bytes: 64 * 1024,
            max_case_bytes: 64 * 1024,
            cases_per_minute: 60,
            text: sysora_redact::Redactor::default(),
        }
    }

    fn outbound(
        settings: FeedSettings,
        redactor: Arc<dyn Redactor>,
        state: LinkState,
    ) -> (HubOutbound, Arc<Shared>) {
        let shared = Arc::new(Shared::new(Queue::new(64, 4 * 1024 * 1024)));
        shared.set_state(state);
        let mut outbound = HubOutbound::new(Arc::clone(&shared), redactor, settings);
        outbound.attach("boot-1", &BTreeMap::from([("host.name".to_owned(), "node-1".to_owned())]));
        (outbound, shared)
    }

    fn drain(shared: &Shared) -> Vec<Record> {
        shared
            .queue
            .take(1000)
            .iter()
            .map(|item| envelope::decode(&item.envelope, item.at_ms).unwrap())
            .collect()
    }

    #[test]
    fn a_status_is_due_once_per_period_and_only_while_the_link_is_up() {
        let (mut feed, shared) = outbound(
            settings(Some(Duration::from_secs(10)), false),
            Arc::new(Strict),
            LinkState::Connected,
        );
        let start = Instant::now();
        assert!(feed.status_due(start));
        assert!(!feed.status_due(start + Duration::from_secs(9)));
        assert!(feed.status_due(start + Duration::from_secs(10)));
        assert_eq!(shared.snapshot().status_skipped, 0);
        let (mut offline, shared) = outbound(
            settings(Some(Duration::from_secs(10)), false),
            Arc::new(Strict),
            LinkState::Backoff,
        );
        assert!(!offline.status_due(start));
        assert!(!offline.status_due(start + Duration::from_secs(60)));
        assert_eq!(shared.snapshot().status_skipped, 2);
        shared.set_state(LinkState::Connected);
        assert!(offline.status_due(start + Duration::from_secs(61)));
    }

    #[test]
    fn without_a_status_period_nothing_is_ever_due() {
        let (mut feed, _) = outbound(settings(None, true), Arc::new(Strict), LinkState::Connected);
        assert!(!feed.status_due(Instant::now()));
    }

    #[test]
    fn a_status_record_carries_the_report_the_boot_and_a_rising_sequence() {
        let (mut feed, shared) = outbound(
            settings(Some(Duration::from_secs(10)), false),
            Arc::new(Strict),
            LinkState::Connected,
        );
        let report = report();
        feed.status(&report, Timestamp::from_unix_millis(1_000));
        feed.status(&report, Timestamp::from_unix_millis(2_000));
        let records = drain(&shared);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].kind, RecordKind::Status);
        assert_eq!(records[0].boot_id, "boot-1");
        assert_eq!((records[0].seq, records[1].seq), (1, 2));
        assert_eq!(records[1].at_ms, 2_000);
        assert_eq!(records[0].content_type, "application/json");
        let payload: serde_json::Value = serde_json::from_slice(&records[0].payload).unwrap();
        assert_eq!(payload["version"], report.version.as_str());
        assert_eq!(payload["ticks"], 1);
        assert_eq!(shared.snapshot().status_records, 2);
    }

    #[test]
    fn strict_redaction_empties_incident_summaries_and_hashes_labels_in_the_status() {
        let mut report = report();
        let subject = Subject {
            metric: "proc.cpu_percent".to_owned(),
            labels: BTreeMap::from([("command".to_owned(), "payroll --user alice".to_owned())]),
        };
        report.incidents.push(Incident {
            id: "cpu-1".to_owned(),
            domain: Domain::Cpu,
            severity: Severity::Warning,
            peak_severity: Severity::Warning,
            opened_at: Timestamp::from_unix_millis(1),
            updated_at: Timestamp::from_unix_millis(1),
            resolved_at: None,
            members: vec![Member {
                finding: "threshold/cpu.high/proc.cpu_percent".to_owned(),
                rule: "cpu.high".to_owned(),
                subject: subject.clone(),
                severity: Severity::Warning,
                summary: "payroll uses too much cpu for alice".to_owned(),
                since: Timestamp::from_unix_millis(1),
                cleared_at: None,
                occurrences: 1,
                last_raised_at: None,
            }],
        });
        let (mut strict, strict_shared) = outbound(
            settings(Some(Duration::from_secs(10)), false),
            Arc::new(Strict),
            LinkState::Connected,
        );
        strict.status(&report, Timestamp::from_unix_millis(1));
        let text = String::from_utf8(drain(&strict_shared).remove(0).payload).unwrap();
        assert!(!text.contains("payroll"), "{text}");
        assert!(!text.contains("alice"), "{text}");
        assert!(text.contains("cpu-1"));
        let (mut open, open_shared) = outbound(
            settings(Some(Duration::from_secs(10)), false),
            Arc::new(Passthrough),
            LinkState::Connected,
        );
        open.status(&report, Timestamp::from_unix_millis(1));
        let text = String::from_utf8(drain(&open_shared).remove(0).payload).unwrap();
        assert!(text.contains("payroll uses too much cpu"), "{text}");
    }

    #[test]
    fn a_status_larger_than_the_bound_loses_its_largest_sections_and_names_them() {
        let mut feed_settings = settings(Some(Duration::from_secs(10)), false);
        let full = serde_json::to_vec(&report()).unwrap().len();
        feed_settings.max_status_bytes = full / 2;
        let (mut feed, shared) = outbound(feed_settings, Arc::new(Strict), LinkState::Connected);
        feed.status(&report(), Timestamp::from_unix_millis(1));
        let records = drain(&shared);
        assert_eq!(records.len(), 1);
        assert!(records[0].payload.len() <= full / 2);
        let payload: serde_json::Value = serde_json::from_slice(&records[0].payload).unwrap();
        assert!(payload["omitted"].as_array().is_some_and(|names| !names.is_empty()));
        assert_eq!(payload["version"], report().version.as_str());
    }

    #[test]
    fn a_status_that_cannot_fit_even_without_its_sections_is_counted_not_sent() {
        let mut feed_settings = settings(Some(Duration::from_secs(10)), false);
        feed_settings.max_status_bytes = 16;
        let (mut feed, shared) = outbound(feed_settings, Arc::new(Strict), LinkState::Connected);
        feed.status(&report(), Timestamp::from_unix_millis(1));
        assert_eq!(drain(&shared), Vec::new());
        assert_eq!(shared.snapshot().status_oversized, 1);
    }

    #[test]
    fn a_case_file_becomes_a_record_keyed_by_its_id() {
        let (mut feed, shared) =
            outbound(settings(None, true), Arc::new(Strict), LinkState::Backoff);
        feed.case_file(&case("memory-1000"), Timestamp::from_unix_millis(7_000));
        let records = drain(&shared);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].kind, RecordKind::CaseFile);
        assert_eq!(records[0].id, "memory-1000");
        assert_eq!(records[0].schema, CASE_SCHEMA);
        assert_eq!(records[0].at_ms, 7_000);
        let payload: serde_json::Value = serde_json::from_slice(&records[0].payload).unwrap();
        assert_eq!(payload["id"], "memory-1000");
        assert_eq!(shared.snapshot().case_records, 1);
    }

    #[test]
    fn case_files_are_not_sent_when_the_option_is_off_or_the_policy_denies_the_destination() {
        let (mut off, shared) =
            outbound(settings(None, false), Arc::new(Strict), LinkState::Connected);
        off.case_file(&case("a"), Timestamp::from_unix_millis(1));
        assert_eq!(drain(&shared), Vec::new());
        let mut denied = settings(None, true);
        denied.egress_allowed = false;
        let (mut gated, shared) = outbound(denied, Arc::new(Strict), LinkState::Connected);
        gated.case_file(&case("a"), Timestamp::from_unix_millis(1));
        assert_eq!(drain(&shared), Vec::new());
        assert_eq!(shared.snapshot().case_records, 0);
    }

    #[test]
    fn secrets_in_a_case_file_are_masked_before_it_is_queued() {
        let (mut feed, shared) =
            outbound(settings(None, true), Arc::new(Strict), LinkState::Connected);
        let mut leaking = case("memory-1");
        leaking.limitations =
            vec!["probe saw token ghp_0123456789abcdefghijklmnopqrstuvwxyzAB".to_owned()];
        feed.case_file(&leaking, Timestamp::from_unix_millis(1));
        let text = String::from_utf8(drain(&shared).remove(0).payload).unwrap();
        assert!(!text.contains("ghp_0123456789"), "{text}");
        assert!(text.contains("probe saw token"));
    }

    #[test]
    fn a_case_file_over_the_bound_loses_its_optional_sections_and_one_that_cannot_fit_is_counted() {
        let mut bounded = settings(None, true);
        bounded.max_case_bytes = 1_500;
        let (mut feed, shared) = outbound(bounded, Arc::new(Strict), LinkState::Connected);
        let mut big = case("memory-2");
        big.limitations = vec!["x".repeat(900); 10];
        feed.case_file(&big, Timestamp::from_unix_millis(1));
        let records = drain(&shared);
        assert_eq!(records.len(), 1);
        assert!(records[0].payload.len() <= 1_500);
        let payload: serde_json::Value = serde_json::from_slice(&records[0].payload).unwrap();
        assert_eq!(payload["omitted"][0], "limitations");
        let mut tiny = settings(None, true);
        tiny.max_case_bytes = 20;
        let (mut feed, shared) = outbound(tiny, Arc::new(Strict), LinkState::Connected);
        feed.case_file(&case("memory-3"), Timestamp::from_unix_millis(1));
        assert_eq!(drain(&shared), Vec::new());
        assert_eq!(shared.snapshot().cases_oversized, 1);
    }

    #[test]
    fn case_files_are_rate_limited_per_minute_and_the_excess_is_counted() {
        let mut limited = settings(None, true);
        limited.cases_per_minute = 3;
        let (mut feed, shared) = outbound(limited, Arc::new(Strict), LinkState::Connected);
        for index in 0..5 {
            feed.case_file(&case(&format!("memory-{index}")), Timestamp::from_unix_millis(1));
        }
        assert_eq!(drain(&shared).len(), 3);
        assert_eq!(shared.snapshot().cases_rate_limited, 2);
        assert_eq!(shared.snapshot().case_records, 3);
    }

    #[test]
    fn the_rate_limit_window_slides() {
        let mut limited = settings(None, true);
        limited.cases_per_minute = 1;
        let (mut feed, _) = outbound(limited, Arc::new(Strict), LinkState::Connected);
        let now = Instant::now();
        assert!(feed.case_allowed(now));
        assert!(!feed.case_allowed(now + Duration::from_secs(59)));
        assert!(feed.case_allowed(now + Duration::from_secs(60)));
    }

    #[test]
    fn attaching_describes_the_host_so_the_link_can_say_hello() {
        let shared = Arc::new(Shared::new(Queue::new(8, 1024)));
        let mut feed =
            HubOutbound::new(Arc::clone(&shared), Arc::new(Strict), settings(None, true));
        assert!(shared.description().is_none());
        feed.attach("boot-9", &BTreeMap::from([("host.name".to_owned(), "n".to_owned())]));
        let description = shared.description().unwrap();
        assert_eq!(description.boot_id, "boot-9");
        assert_eq!(description.resource["host.name"], "n");
    }

    #[test]
    fn invalid_feed_settings_are_named() {
        assert!(settings(None, false).problem().is_none());
        let mut denied = settings(None, true);
        denied.egress_allowed = false;
        assert!(denied.problem().unwrap().contains("egress"));
        assert!(settings(Some(Duration::ZERO), false).problem().is_some());
        let mut limit = settings(None, true);
        limit.cases_per_minute = 0;
        assert!(limit.problem().is_some());
        let mut size = settings(Some(Duration::from_secs(1)), false);
        size.max_status_bytes = 0;
        assert!(size.problem().is_some());
        let off = FeedSettings { egress_allowed: false, ..settings(None, false) };
        assert!(off.problem().is_none());
    }
}
