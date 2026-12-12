use std::path::Path;

use sysora_telemetry::{Labels, Metric, Sample};

use crate::buffer::SampleBuffer;
use crate::metric::{
    NET_TCP_ERRORS_PER_SECOND, NET_TCP_ESTABLISHED, NET_TCP_RESETS_PER_SECOND,
    NET_TCP_RETRANSMIT_PERCENT, NET_TCP_RETRANSMITS_PER_SECOND,
};
use crate::parse::read_text;
use crate::{CollectContext, CollectError, Collector, RateTracker};

#[derive(Clone, Copy, Debug, Default)]
struct TcpCounters {
    established: Option<u64>,
    out_segments: Option<u64>,
    retransmits: Option<u64>,
    in_errors: Option<u64>,
    out_resets: Option<u64>,
}

fn parse_tcp(path: &Path, text: &str) -> Result<TcpCounters, CollectError> {
    let mut sections = text.lines().filter_map(|line| line.strip_prefix("Tcp:"));
    let header =
        sections.next().ok_or_else(|| CollectError::parse(path, "there is no Tcp section"))?;
    let values = sections
        .next()
        .ok_or_else(|| CollectError::parse(path, "the Tcp section has no values"))?;
    let lookup = |name: &str| -> Option<u64> {
        let index = header.split_whitespace().position(|column| column == name)?;
        values.split_whitespace().nth(index)?.parse().ok()
    };
    let counters = TcpCounters {
        established: lookup("CurrEstab"),
        out_segments: lookup("OutSegs"),
        retransmits: lookup("RetransSegs"),
        in_errors: lookup("InErrs"),
        out_resets: lookup("OutRsts"),
    };
    let known = [
        counters.established,
        counters.out_segments,
        counters.retransmits,
        counters.in_errors,
        counters.out_resets,
    ];
    if known.iter().all(Option::is_none) {
        return Err(CollectError::parse(path, "the Tcp section has no known columns"));
    }
    Ok(counters)
}

#[derive(Clone, Debug, Default)]
pub struct TcpCollector {
    rates: RateTracker,
}

impl TcpCollector {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Collector for TcpCollector {
    fn name(&self) -> &'static str {
        "tcp"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let path = context.paths.proc_path("net/snmp");
        let counters = parse_tcp(&path, &read_text(&path)?)?;
        let at = context.at;
        let mut buffer = SampleBuffer::new(at);
        if let Some(established) = counters.established {
            buffer.count(&NET_TCP_ESTABLISHED, established);
        }
        let unlabeled = Labels::new();
        let mut settled = |key: &str, total: Option<u64>, metric: &Metric| {
            let step = self.rates.rate(key, total?, context.elapsed);
            context.settle(metric, &unlabeled, step)
        };
        let out_rate = settled("out", counters.out_segments, &NET_TCP_RETRANSMIT_PERCENT);
        let retransmit_rate =
            settled("retransmits", counters.retransmits, &NET_TCP_RETRANSMITS_PER_SECOND);
        let reset_rate = settled("resets", counters.out_resets, &NET_TCP_RESETS_PER_SECOND);
        let error_rate = settled("errors", counters.in_errors, &NET_TCP_ERRORS_PER_SECOND);
        for (value, metric) in [
            (retransmit_rate, &NET_TCP_RETRANSMITS_PER_SECOND),
            (reset_rate, &NET_TCP_RESETS_PER_SECOND),
            (error_rate, &NET_TCP_ERRORS_PER_SECOND),
        ] {
            if let Some(value) = value {
                buffer.gauge(metric, value);
            }
        }
        if let (Some(retransmits), Some(sent)) = (retransmit_rate, out_rate)
            && sent > 0.0
        {
            buffer.gauge(&NET_TCP_RETRANSMIT_PERCENT, retransmits / sent * 100.0);
        }
        Ok(buffer.finish())
    }
}

#[cfg(test)]
mod tests {
    use super::TcpCollector;
    use crate::Collector;
    use crate::testing::{FakeHost, assert_close, has, value};

    fn snmp(
        established: u64,
        out_segments: u64,
        retransmits: u64,
        errors: u64,
        resets: u64,
    ) -> String {
        format!(
            "Ip: Forwarding DefaultTTL InReceives\nIp: 1 64 1000\n\
             Tcp: RtoAlgorithm RtoMin RtoMax MaxConn ActiveOpens PassiveOpens AttemptFails \
             EstabResets CurrEstab InSegs OutSegs RetransSegs InErrs OutRsts InCsumErrors\n\
             Tcp: 1 200 120000 -1 100 200 3 4 {established} 100000 {out_segments} {retransmits} \
             {errors} {resets} 0\n\
             Udp: InDatagrams NoPorts InErrors OutDatagrams\nUdp: 1 2 3 4\n"
        )
    }

    #[test]
    fn the_first_round_only_reports_established_connections() {
        let host = FakeHost::new();
        host.proc("net/snmp", &snmp(42, 90_000, 900, 5, 6));
        let samples = TcpCollector::new().collect(&host.context(0)).unwrap();
        assert_close(value(&samples, "net.tcp_established"), 42.0);
        assert_eq!(samples.len(), 1);
    }

    #[test]
    fn later_rounds_report_exact_rates_and_the_retransmit_percentage() {
        let host = FakeHost::new();
        let mut collector = TcpCollector::new();
        host.proc("net/snmp", &snmp(42, 90_000, 900, 5, 6));
        collector.collect(&host.context(0)).unwrap();
        host.proc("net/snmp", &snmp(50, 100_000, 1_000, 15, 26));
        let samples = collector.collect(&host.context(10)).unwrap();
        assert_close(value(&samples, "net.tcp_established"), 50.0);
        assert_close(value(&samples, "net.tcp_retransmits_per_second"), 10.0);
        assert_close(value(&samples, "net.tcp_resets_per_second"), 2.0);
        assert_close(value(&samples, "net.tcp_errors_per_second"), 1.0);
        assert_close(value(&samples, "net.tcp_retransmit_percent"), 1.0);
    }

    #[test]
    fn an_idle_interval_has_no_retransmit_percentage() {
        let host = FakeHost::new();
        let mut collector = TcpCollector::new();
        host.proc("net/snmp", &snmp(1, 500, 5, 0, 0));
        collector.collect(&host.context(0)).unwrap();
        let samples = collector.collect(&host.context(10)).unwrap();
        assert!(!has(&samples, "net.tcp_retransmit_percent"));
        assert_close(value(&samples, "net.tcp_retransmits_per_second"), 0.0);
    }

    #[test]
    fn a_file_without_a_tcp_section_is_a_parse_error() {
        let host = FakeHost::new();
        for content in ["", "Ip: A B\nIp: 1 2\n", "Tcp: CurrEstab\n", "Tcp: Unknown\nTcp: 1\n"] {
            host.proc("net/snmp", content);
            let error = TcpCollector::new().collect(&host.context(0)).unwrap_err();
            assert!(!error.is_unavailable(), "{content:?}");
        }
    }

    #[test]
    fn a_missing_file_is_unavailable() {
        let host = FakeHost::new();
        assert!(TcpCollector::new().collect(&host.context(0)).unwrap_err().is_unavailable());
    }
}
