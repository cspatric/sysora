use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};
use sysora_spool::Stats as SpoolStats;

use crate::queue::Queue;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LinkState {
    #[default]
    Starting,
    NotEnrolled,
    Connecting,
    Connected,
    Backoff,
    Refused,
    Stopped,
}

impl LinkState {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::NotEnrolled => "not_enrolled",
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Backoff => "backoff",
            Self::Refused => "refused",
            Self::Stopped => "stopped",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SpoolSnapshot {
    pub pending_records: u64,
    pub pending_bytes: u64,
    pub disk_bytes: u64,
    pub dropped_records: u64,
    pub dropped_bytes: u64,
    pub corrupt_records: u64,
    pub oldest_pending_ms: u64,
}

impl From<SpoolStats> for SpoolSnapshot {
    fn from(stats: SpoolStats) -> Self {
        Self {
            pending_records: stats.pending_records,
            pending_bytes: stats.pending_bytes,
            disk_bytes: stats.disk_bytes,
            dropped_records: stats.dropped_records,
            dropped_bytes: stats.dropped_bytes,
            corrupt_records: stats.corrupt_records,
            oldest_pending_ms: stats.oldest_pending_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UplinkStats {
    pub state: LinkState,
    pub protocol: u32,
    pub sessions: u64,
    pub failed_attempts: u64,
    pub connection_losses: u64,
    pub renewals: u64,
    pub batches_sent: u64,
    pub records_acked: u64,
    pub duplicates: u64,
    pub rejected_records: u64,
    pub deferred_batches: u64,
    pub queue_pending: u64,
    pub queue_dropped_records: u64,
    pub queue_dropped_bytes: u64,
    pub filtered_records: u64,
    pub oversized_records: u64,
    pub undecodable_records: u64,
    pub spool_errors: u64,
    pub status_records: u64,
    pub status_skipped: u64,
    pub status_oversized: u64,
    pub case_records: u64,
    pub cases_oversized: u64,
    pub cases_rate_limited: u64,
    pub spool: SpoolSnapshot,
    pub last_ack_ms: u64,
    pub clock_skew_ms: i64,
    pub last_error: Option<String>,
}

impl UplinkStats {
    #[must_use]
    pub fn dropped_records(&self) -> u64 {
        self.spool
            .dropped_records
            .saturating_add(self.spool.corrupt_records)
            .saturating_add(self.queue_dropped_records)
            .saturating_add(self.oversized_records)
            .saturating_add(self.undecodable_records)
            .saturating_add(self.spool_errors)
    }

    #[must_use]
    pub fn producer_skipped(&self) -> u64 {
        self.status_skipped
            .saturating_add(self.status_oversized)
            .saturating_add(self.cases_oversized)
            .saturating_add(self.cases_rate_limited)
    }

    #[must_use]
    pub fn dropped_bytes(&self) -> u64 {
        self.spool.dropped_bytes.saturating_add(self.queue_dropped_bytes)
    }

    #[must_use]
    pub fn connected(&self) -> bool {
        self.state == LinkState::Connected
    }

    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "state": self.state.as_str(),
            "protocol": self.protocol,
            "sessions": self.sessions,
            "failed_attempts": self.failed_attempts,
            "connection_losses": self.connection_losses,
            "renewals": self.renewals,
            "batches_sent": self.batches_sent,
            "records_acked": self.records_acked,
            "duplicates": self.duplicates,
            "rejected_records": self.rejected_records,
            "deferred_batches": self.deferred_batches,
            "queue_pending": self.queue_pending,
            "dropped_records": self.dropped_records(),
            "dropped_bytes": self.dropped_bytes(),
            "filtered_records": self.filtered_records,
            "spool": {
                "pending_records": self.spool.pending_records,
                "pending_bytes": self.spool.pending_bytes,
                "disk_bytes": self.spool.disk_bytes,
                "dropped_records": self.spool.dropped_records,
                "corrupt_records": self.spool.corrupt_records,
                "oldest_pending_ms": self.spool.oldest_pending_ms,
            },
            "queue_dropped_records": self.queue_dropped_records,
            "oversized_records": self.oversized_records,
            "undecodable_records": self.undecodable_records,
            "spool_errors": self.spool_errors,
            "status_records": self.status_records,
            "status_skipped": self.status_skipped,
            "status_oversized": self.status_oversized,
            "case_records": self.case_records,
            "cases_oversized": self.cases_oversized,
            "cases_rate_limited": self.cases_rate_limited,
            "last_ack_ms": self.last_ack_ms,
            "clock_skew_ms": self.clock_skew_ms,
            "last_error": self.last_error,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Description {
    pub(crate) boot_id: String,
    pub(crate) resource: BTreeMap<String, String>,
}

#[derive(Debug)]
pub(crate) struct Shared {
    pub(crate) queue: Queue,
    stats: Mutex<UplinkStats>,
    description: Mutex<Option<Description>>,
}

impl Shared {
    pub(crate) fn new(queue: Queue) -> Self {
        Self { queue, stats: Mutex::new(UplinkStats::default()), description: Mutex::new(None) }
    }

    fn stats_lock(&self) -> MutexGuard<'_, UplinkStats> {
        self.stats.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn update(&self, change: impl FnOnce(&mut UplinkStats)) {
        change(&mut self.stats_lock());
    }

    pub(crate) fn snapshot(&self) -> UplinkStats {
        let mut stats = self.stats_lock().clone();
        let (dropped, bytes) = self.queue.dropped();
        stats.queue_dropped_records = dropped;
        stats.queue_dropped_bytes = bytes;
        stats.queue_pending = u64::try_from(self.queue.len()).unwrap_or(u64::MAX);
        stats
    }

    pub(crate) fn set_state(&self, state: LinkState) {
        self.stats_lock().state = state;
    }

    pub(crate) fn fail(&self, message: &str) {
        let mut stats = self.stats_lock();
        stats.last_error = Some(message.chars().take(200).collect());
    }

    pub(crate) fn describe(&self, description: Description) {
        *self.description.lock().unwrap_or_else(PoisonError::into_inner) = Some(description);
        self.queue.poke();
    }

    pub(crate) fn describe_if_missing(&self, description: impl FnOnce() -> Description) {
        let mut slot = self.description.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.is_none() {
            *slot = Some(description());
            drop(slot);
            self.queue.poke();
        }
    }

    pub(crate) fn description(&self) -> Option<Description> {
        self.description.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

#[cfg(test)]
mod tests {
    use super::{LinkState, SpoolSnapshot, UplinkStats};

    #[test]
    fn dropped_records_add_every_way_a_record_can_be_lost() {
        let stats = UplinkStats {
            spool: SpoolSnapshot {
                dropped_records: 5,
                corrupt_records: 2,
                ..SpoolSnapshot::default()
            },
            queue_dropped_records: 3,
            oversized_records: 1,
            undecodable_records: 4,
            spool_errors: 6,
            filtered_records: 100,
            ..UplinkStats::default()
        };
        assert_eq!(stats.dropped_records(), 21);
    }

    #[test]
    fn producer_skips_add_every_way_a_snapshot_or_case_is_not_sent_and_are_not_losses() {
        let stats = UplinkStats {
            status_skipped: 1,
            status_oversized: 2,
            cases_oversized: 4,
            cases_rate_limited: 8,
            status_records: 100,
            case_records: 100,
            ..UplinkStats::default()
        };
        assert_eq!(stats.producer_skipped(), 15);
        assert_eq!(stats.dropped_records(), 0);
        let json = stats.to_json();
        assert_eq!(json["status_records"], 100);
        assert_eq!(json["cases_rate_limited"], 8);
    }

    #[test]
    fn the_json_form_names_the_state_and_the_spool() {
        let stats = UplinkStats { state: LinkState::Connected, ..UplinkStats::default() };
        let json = stats.to_json();
        assert_eq!(json["state"], "connected");
        assert_eq!(json["spool"]["pending_records"], 0);
        assert!(stats.connected());
    }

    #[test]
    fn every_state_has_a_distinct_name() {
        let names: std::collections::BTreeSet<&str> = [
            LinkState::Starting,
            LinkState::NotEnrolled,
            LinkState::Connecting,
            LinkState::Connected,
            LinkState::Backoff,
            LinkState::Refused,
            LinkState::Stopped,
        ]
        .iter()
        .map(|state| state.as_str())
        .collect();
        assert_eq!(names.len(), 7);
    }
}
