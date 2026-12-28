use std::sync::Arc;

use sysora_observers::Outcome;
use sysora_observers::{Observer, Output, Update};
use sysora_telemetry::{Metric, Sample, Timestamp, Unit, lossy_f64};

use crate::stats::{Shared, UplinkStats};

pub const CONNECTED: Metric = Metric::gauge("agent.hub.connected", Unit::Count);
pub const SPOOL_PENDING_RECORDS: Metric =
    Metric::gauge("agent.hub.spool_pending_records", Unit::Count);
pub const SPOOL_PENDING_BYTES: Metric = Metric::gauge("agent.hub.spool_pending_bytes", Unit::Bytes);
pub const SPOOL_OLDEST_PENDING_SECONDS: Metric =
    Metric::gauge("agent.hub.spool_oldest_pending_seconds", Unit::Seconds);
pub const CLOCK_SKEW_SECONDS: Metric = Metric::gauge("agent.hub.clock_skew_seconds", Unit::Seconds);
pub const DROPPED_RECORDS_TOTAL: Metric =
    Metric::counter("agent.hub.dropped_records_total", Unit::Count);
pub const DROPPED_BYTES_TOTAL: Metric =
    Metric::counter("agent.hub.dropped_bytes_total", Unit::Bytes);
pub const REJECTED_RECORDS_TOTAL: Metric =
    Metric::counter("agent.hub.rejected_records_total", Unit::Count);
pub const RECORDS_ACKED_TOTAL: Metric =
    Metric::counter("agent.hub.records_acked_total", Unit::Count);
pub const RECONNECTS_TOTAL: Metric = Metric::counter("agent.hub.reconnects_total", Unit::Count);
pub const STATUS_RECORDS_TOTAL: Metric =
    Metric::counter("agent.hub.status_records_total", Unit::Count);
pub const CASE_RECORDS_TOTAL: Metric = Metric::counter("agent.hub.case_records_total", Unit::Count);
pub const PRODUCER_SKIPPED_TOTAL: Metric =
    Metric::counter("agent.hub.producer_skipped_total", Unit::Count);

static ALL: &[Metric] = &[
    CONNECTED,
    SPOOL_PENDING_RECORDS,
    SPOOL_PENDING_BYTES,
    SPOOL_OLDEST_PENDING_SECONDS,
    CLOCK_SKEW_SECONDS,
    DROPPED_RECORDS_TOTAL,
    DROPPED_BYTES_TOTAL,
    REJECTED_RECORDS_TOTAL,
    RECORDS_ACKED_TOTAL,
    RECONNECTS_TOTAL,
    STATUS_RECORDS_TOTAL,
    CASE_RECORDS_TOTAL,
    PRODUCER_SKIPPED_TOTAL,
];

#[must_use]
pub fn catalog() -> &'static [Metric] {
    ALL
}

#[allow(clippy::cast_precision_loss)]
fn signed_seconds(millis: i64) -> f64 {
    millis as f64 / 1000.0
}

#[must_use]
pub fn samples(stats: &UplinkStats, at: Timestamp) -> Vec<Sample> {
    let now_ms = at.as_unix_millis();
    let oldest_seconds = if stats.spool.pending_records == 0 || stats.spool.oldest_pending_ms == 0 {
        0.0
    } else {
        lossy_f64(now_ms.saturating_sub(stats.spool.oldest_pending_ms)) / 1000.0
    };
    let reconnects = stats.failed_attempts.saturating_add(stats.connection_losses);
    vec![
        Sample::new(&CONNECTED, if stats.connected() { 1.0 } else { 0.0 }, at),
        Sample::new(&SPOOL_PENDING_RECORDS, lossy_f64(stats.spool.pending_records), at),
        Sample::new(&SPOOL_PENDING_BYTES, lossy_f64(stats.spool.pending_bytes), at),
        Sample::new(&SPOOL_OLDEST_PENDING_SECONDS, oldest_seconds, at),
        Sample::new(&CLOCK_SKEW_SECONDS, signed_seconds(stats.clock_skew_ms), at),
        Sample::new(&DROPPED_RECORDS_TOTAL, lossy_f64(stats.dropped_records()), at),
        Sample::new(&DROPPED_BYTES_TOTAL, lossy_f64(stats.dropped_bytes()), at),
        Sample::new(&REJECTED_RECORDS_TOTAL, lossy_f64(stats.rejected_records), at),
        Sample::new(&RECORDS_ACKED_TOTAL, lossy_f64(stats.records_acked), at),
        Sample::new(&RECONNECTS_TOTAL, lossy_f64(reconnects), at),
        Sample::new(&STATUS_RECORDS_TOTAL, lossy_f64(stats.status_records), at),
        Sample::new(&CASE_RECORDS_TOTAL, lossy_f64(stats.case_records), at),
        Sample::new(&PRODUCER_SKIPPED_TOTAL, lossy_f64(stats.producer_skipped()), at),
    ]
}

#[derive(Debug)]
pub struct HubVitals {
    shared: Arc<Shared>,
}

impl HubVitals {
    pub(crate) fn new(shared: Arc<Shared>) -> Self {
        Self { shared }
    }
}

impl Observer for HubVitals {
    fn name(&self) -> &'static str {
        "hub"
    }

    fn observe(&mut self, update: &Update<'_>, output: &mut Output) {
        for sample in samples(&self.shared.snapshot(), update.at) {
            output.sample(sample);
        }
        output.record(Outcome::Evaluated);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use sysora_telemetry::Timestamp;

    use super::{catalog, samples};
    use crate::stats::{LinkState, SpoolSnapshot, UplinkStats};

    fn value(stats: &UplinkStats, name: &str) -> f64 {
        samples(stats, Timestamp::from_unix_millis(100_000))
            .iter()
            .find(|sample| sample.metric.name() == name)
            .map(|sample| sample.value)
            .unwrap()
    }

    #[test]
    fn every_catalogued_series_is_reported_exactly_once() {
        let reported: Vec<String> =
            samples(&UplinkStats::default(), Timestamp::from_unix_millis(1))
                .iter()
                .map(|sample| sample.metric.name().to_owned())
                .collect();
        let expected: Vec<String> =
            catalog().iter().map(|metric| metric.name().to_owned()).collect();
        assert_eq!(reported, expected);
        let unique: BTreeSet<&String> = reported.iter().collect();
        assert_eq!(unique.len(), reported.len());
        assert!(reported.iter().all(|name| name.starts_with("agent.hub.")));
    }

    #[test]
    fn values_are_carried_over_exactly() {
        let stats = UplinkStats {
            state: LinkState::Connected,
            spool: SpoolSnapshot {
                pending_records: 12,
                pending_bytes: 3400,
                oldest_pending_ms: 40_000,
                dropped_records: 5,
                dropped_bytes: 500,
                corrupt_records: 1,
                disk_bytes: 9999,
            },
            queue_dropped_records: 2,
            oversized_records: 1,
            rejected_records: 4,
            records_acked: 70,
            failed_attempts: 3,
            connection_losses: 2,
            clock_skew_ms: -2_500,
            status_records: 6,
            case_records: 2,
            status_skipped: 3,
            cases_rate_limited: 1,
            ..UplinkStats::default()
        };
        assert!((value(&stats, "agent.hub.connected") - 1.0).abs() < f64::EPSILON);
        assert!((value(&stats, "agent.hub.spool_pending_records") - 12.0).abs() < f64::EPSILON);
        assert!((value(&stats, "agent.hub.spool_pending_bytes") - 3400.0).abs() < f64::EPSILON);
        assert!((value(&stats, "agent.hub.spool_oldest_pending_seconds") - 60.0).abs() < 1e-9);
        assert!((value(&stats, "agent.hub.dropped_records_total") - 9.0).abs() < f64::EPSILON);
        assert!((value(&stats, "agent.hub.rejected_records_total") - 4.0).abs() < f64::EPSILON);
        assert!((value(&stats, "agent.hub.records_acked_total") - 70.0).abs() < f64::EPSILON);
        assert!((value(&stats, "agent.hub.reconnects_total") - 5.0).abs() < f64::EPSILON);
        assert!((value(&stats, "agent.hub.clock_skew_seconds") + 2.5).abs() < 1e-9);
        assert!((value(&stats, "agent.hub.status_records_total") - 6.0).abs() < f64::EPSILON);
        assert!((value(&stats, "agent.hub.case_records_total") - 2.0).abs() < f64::EPSILON);
        assert!((value(&stats, "agent.hub.producer_skipped_total") - 4.0).abs() < f64::EPSILON);
    }

    #[test]
    fn an_empty_spool_reports_no_age_and_a_disconnected_link_reports_zero() {
        let stats = UplinkStats::default();
        assert!(value(&stats, "agent.hub.spool_oldest_pending_seconds").abs() < f64::EPSILON);
        assert!(value(&stats, "agent.hub.connected").abs() < f64::EPSILON);
    }
}
