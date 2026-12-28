use sysora_telemetry::{Metric, Unit};

use crate::metric::define_metrics;

define_metrics! {
    CPU_CORE_IOWAIT_PERCENT = gauge("cpu.core_iowait_percent", Percent);

    SYSTEMD_UNITS = gauge("systemd.units", Count);
    SYSTEMD_FAILED_UNITS = gauge("systemd.failed_units", Count);
    SYSTEMD_RESTARTING_UNITS = gauge("systemd.restarting_units", Count);
    SYSTEMD_FLAPPING_UNITS = gauge("systemd.flapping_units", Count);
    SYSTEMD_UNITS_STARTED_RECENTLY = gauge("systemd.units_started_recently", Count);
    SYSTEMD_RESTARTS_IN_WINDOW = gauge("systemd.restarts_in_window", Count);
    SYSTEMD_FAILED_UNITS_BY_RESULT = gauge("systemd.failed_units_by_result", Count);
    SYSTEMD_TRACKED_UNITS = gauge("systemd.tracked_units", Count);
    SYSTEMD_UNITS_REFRESHED = gauge("systemd.units_refreshed", Count);
    SYSTEMD_UNIT_RESTARTS = gauge("systemd.unit_restarts", Count);
    SYSTEMD_UNIT_FAILED = gauge("systemd.unit_failed", Count);
    SYSTEMD_UNIT_AGE_SECONDS = gauge("systemd.unit_age_seconds", Seconds);

    NET_TCP_DIAG_SOCKETS = gauge("net.tcp_diag_sockets", Count);
    NET_TCP_DIAG_RECV_QUEUE_BYTES = gauge("net.tcp_diag_recv_queue_bytes", Bytes);
    NET_TCP_DIAG_SEND_QUEUE_BYTES = gauge("net.tcp_diag_send_queue_bytes", Bytes);
    NET_TCP_DIAG_RECV_QUEUE_MAX_BYTES = gauge("net.tcp_diag_recv_queue_max_bytes", Bytes);
    NET_TCP_DIAG_SEND_QUEUE_MAX_BYTES = gauge("net.tcp_diag_send_queue_max_bytes", Bytes);
    NET_TCP_DIAG_LISTEN_QUEUES_FULL = gauge("net.tcp_diag_listen_queues_full", Count);
    NET_TCP_DIAG_RETRANSMITTING_SOCKETS = gauge("net.tcp_diag_retransmitting_sockets", Count);
    NET_TCP_DIAG_DROPPED_TOTAL = counter("net.tcp_diag_dropped_total", Count);

    JOURNAL_ENTRIES_TOTAL = counter("journal.entries_total", Count);
    JOURNAL_ENTRIES_PER_SECOND = gauge("journal.entries_per_second", CountPerSecond);
    JOURNAL_UNIT_ENTRIES_TOTAL = counter("journal.unit_entries_total", Count);
    JOURNAL_UNLABELED_ENTRIES_TOTAL = counter("journal.unlabeled_entries_total", Count);
    JOURNAL_UNIT_FAILURES_TOTAL = counter("journal.unit_failures_total", Count);
    JOURNAL_JOB_FAILURES_TOTAL = counter("journal.job_failures_total", Count);
    JOURNAL_UNIT_RESTARTS_TOTAL = counter("journal.unit_restarts_total", Count);
    JOURNAL_MALFORMED_TOTAL = counter("journal.malformed_total", Count);
    JOURNAL_ROUNDS_TRUNCATED_TOTAL = counter("journal.rounds_truncated_total", Count);
    JOURNAL_CURSOR_RESETS_TOTAL = counter("journal.cursor_resets_total", Count);
}

pub(crate) fn catalog() -> &'static [Metric] {
    ALL
}

#[cfg(test)]
mod tests {
    use super::catalog;
    use crate::testing::assert_catalog_conventions;

    #[test]
    fn the_catalog_follows_the_naming_conventions() {
        assert_catalog_conventions(catalog());
    }
}
