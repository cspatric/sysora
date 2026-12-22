use sysora_telemetry::{Metric, Unit};

use crate::metric::define_metrics;

define_metrics! {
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
