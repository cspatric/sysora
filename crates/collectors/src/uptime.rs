use sysora_telemetry::Sample;

use crate::buffer::SampleBuffer;
use crate::metric::HOST_UPTIME_SECONDS;
use crate::parse::{read_text, single_number};
use crate::{CollectContext, CollectError, Collector};

#[derive(Clone, Copy, Debug, Default)]
pub struct UptimeCollector;

impl UptimeCollector {
    pub fn new() -> Self {
        Self
    }
}

impl Collector for UptimeCollector {
    fn name(&self) -> &'static str {
        "uptime"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let path = context.paths.proc_path("uptime");
        let seconds: f64 = single_number(&path, &read_text(&path)?)?;
        if !seconds.is_finite() || seconds < 0.0 {
            return Err(CollectError::parse(&path, "the uptime is not a positive number"));
        }
        let mut buffer = SampleBuffer::new(context.at);
        buffer.gauge(&HOST_UPTIME_SECONDS, seconds);
        Ok(buffer.finish())
    }
}

#[cfg(test)]
mod tests {
    use super::UptimeCollector;
    use crate::Collector;
    use crate::testing::{FakeHost, assert_close, value};

    #[test]
    fn reports_the_uptime_in_seconds() {
        let host = FakeHost::new();
        host.proc("uptime", "12345.67 54321.00\n");
        let samples = UptimeCollector::new().collect(&host.context(0)).unwrap();
        assert_close(value(&samples, "host.uptime_seconds"), 12_345.67);
    }

    #[test]
    fn nonsense_is_a_parse_error() {
        let host = FakeHost::new();
        for content in ["", "soon\n", "-5.0 1.0\n", "NaN 1.0\n"] {
            host.proc("uptime", content);
            assert!(UptimeCollector::new().collect(&host.context(0)).is_err(), "{content:?}");
        }
    }

    #[test]
    fn a_missing_file_is_unavailable() {
        let host = FakeHost::new();
        assert!(UptimeCollector::new().collect(&host.context(0)).unwrap_err().is_unavailable());
    }
}
