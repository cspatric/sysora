use std::path::Path;

use sysora_telemetry::{CapabilityState, GapReason, Labels, Metric, Reason, ReasonCode, Sample};

use crate::buffer::SampleBuffer;
use crate::math::percent_of;
use crate::metric::{
    NET_TCP_ERRORS_PER_SECOND, NET_TCP_ESTABLISHED, NET_TCP_RESETS_PER_SECOND,
    NET_TCP_RETRANSMIT_PERCENT, NET_TCP_RETRANSMITS_PER_SECOND,
};
use crate::parse::read_text;
use crate::{CollectContext, CollectError, Collector, RateTracker, Step};

const MIN_DATA_SEGMENTS: u64 = 100;

#[derive(Clone, Copy, Debug, Default)]
struct TcpCounters {
    established: Option<u64>,
    retransmits: Option<u64>,
    in_errors: Option<u64>,
    out_resets: Option<u64>,
}

fn column(text: &str, prefix: &str, name: &str) -> Option<u64> {
    let mut section = text.lines().filter_map(|line| line.strip_prefix(prefix));
    let header = section.next()?;
    let values = section.next()?;
    let index = header.split_whitespace().position(|column| column == name)?;
    values.split_whitespace().nth(index)?.parse().ok()
}

fn parse_tcp(path: &Path, text: &str) -> Result<TcpCounters, CollectError> {
    let mut sections = text.lines().filter_map(|line| line.strip_prefix("Tcp:"));
    sections.next().ok_or_else(|| CollectError::parse(path, "there is no Tcp section"))?;
    if sections.next().is_none() {
        return Err(CollectError::parse(path, "the Tcp section has no values"));
    }
    let counters = TcpCounters {
        established: column(text, "Tcp:", "CurrEstab").filter(|value| !is_negative(*value)),
        retransmits: column(text, "Tcp:", "RetransSegs"),
        in_errors: column(text, "Tcp:", "InErrs"),
        out_resets: column(text, "Tcp:", "OutRsts"),
    };
    let known =
        [counters.established, counters.retransmits, counters.in_errors, counters.out_resets];
    if known.iter().all(Option::is_none) && column(text, "Tcp:", "CurrEstab").is_none() {
        return Err(CollectError::parse(path, "the Tcp section has no known columns"));
    }
    Ok(counters)
}

fn is_negative(printed_unsigned: u64) -> bool {
    printed_unsigned > i64::MAX.unsigned_abs()
}

#[derive(Clone, Debug, Default)]
pub struct TcpCollector {
    rates: RateTracker,
}

impl TcpCollector {
    pub fn new() -> Self {
        Self::default()
    }

    fn original_data_segments(context: &CollectContext<'_>) -> Option<u64> {
        let path = context.paths.proc_path("net/netstat");
        let reason = match read_text(&path) {
            Ok(text) => match column(&text, "TcpExt:", "TCPOrigDataSent") {
                Some(total) => return Some(total),
                None => Reason::new(
                    ReasonCode::NotPresent,
                    "this kernel does not print TCPOrigDataSent in /proc/net/netstat",
                ),
            },
            Err(error) => Reason::new(error.capability().1, error.to_string()),
        };
        let state = match reason.code {
            ReasonCode::PermissionDenied => CapabilityState::Denied,
            ReasonCode::NotPresent => CapabilityState::Unsupported,
            _ => CapabilityState::Degraded,
        };
        context.notes().signal(&NET_TCP_RETRANSMIT_PERCENT, &Labels::new(), state, reason);
        None
    }
}

impl Collector for TcpCollector {
    fn name(&self) -> &'static str {
        "tcp"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let path = context.paths.proc_path("net/snmp");
        let counters = parse_tcp(&path, &read_text(&path)?)?;
        let mut buffer = SampleBuffer::new(context.at);
        if let Some(established) = counters.established {
            buffer.count(&NET_TCP_ESTABLISHED, established);
        }
        let unlabeled = Labels::new();
        let mut settled = |key: &str, total: Option<u64>, metric: &Metric| {
            let step = self.rates.rate(key, total?, context.elapsed);
            context.settle(metric, &unlabeled, step)
        };
        let rated = [
            ("retransmits", counters.retransmits, &NET_TCP_RETRANSMITS_PER_SECOND),
            ("resets", counters.out_resets, &NET_TCP_RESETS_PER_SECOND),
            ("errors", counters.in_errors, &NET_TCP_ERRORS_PER_SECOND),
        ];
        for (key, total, metric) in rated {
            if let Some(value) = settled(key, total, metric) {
                buffer.gauge(metric, value);
            }
        }
        let original = Self::original_data_segments(context);
        let metric = &NET_TCP_RETRANSMIT_PERCENT;
        let retransmitted = counters.retransmits.map(|total| self.rates.delta("segments", total));
        let sent = original.map(|total| self.rates.delta("data_segments", total));
        if let Some((retransmitted, sent)) = retransmitted.zip(sent) {
            if retransmitted.is_reset() || sent.is_reset() {
                context.notes().interrupt(metric, &unlabeled, GapReason::CounterReset);
            }
            if let (Step::Value(retransmitted), Step::Value(original)) = (retransmitted, sent) {
                let total = retransmitted.saturating_add(original);
                if total >= MIN_DATA_SEGMENTS
                    && let Some(percent) = percent_of(retransmitted, total)
                {
                    buffer.gauge(metric, percent);
                }
            }
        }
        Ok(buffer.finish())
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::{CapabilityState, GapReason};

    use super::TcpCollector;
    use crate::Collector;
    use crate::testing::{FakeHost, assert_close, has, interruptions, signals, value};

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

    fn netstat(original_data: u64) -> String {
        format!(
            "TcpExt: SyncookiesSent TCPOrigDataSent TCPTimeouts\nTcpExt: 0 {original_data} 3\n\
             IpExt: InNoRoutes\nIpExt: 0\n"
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
        host.proc("net/snmp", &snmp(42, 90_000, 900, 5, 6)).proc("net/netstat", &netstat(10_000));
        collector.collect(&host.context(0)).unwrap();
        host.proc("net/snmp", &snmp(50, 100_000, 1_000, 15, 26))
            .proc("net/netstat", &netstat(19_900));
        let samples = collector.collect(&host.context(10)).unwrap();
        assert_close(value(&samples, "net.tcp_established"), 50.0);
        assert_close(value(&samples, "net.tcp_retransmits_per_second"), 10.0);
        assert_close(value(&samples, "net.tcp_resets_per_second"), 2.0);
        assert_close(value(&samples, "net.tcp_errors_per_second"), 1.0);
        assert_close(value(&samples, "net.tcp_retransmit_percent"), 1.0);
    }

    #[test]
    fn the_percentage_counts_retransmissions_against_original_data_segments() {
        let host = FakeHost::new();
        let mut collector = TcpCollector::new();
        host.proc("net/snmp", &snmp(1, 90_000, 0, 0, 0)).proc("net/netstat", &netstat(0));
        collector.collect(&host.context(0)).unwrap();
        host.proc("net/snmp", &snmp(1, 5_000_000, 25, 0, 0)).proc("net/netstat", &netstat(75));
        let samples = collector.collect(&host.context(10)).unwrap();
        assert_close(value(&samples, "net.tcp_retransmit_percent"), 25.0);
    }

    #[test]
    fn a_quiet_interval_below_the_volume_floor_has_no_percentage() {
        let host = FakeHost::new();
        let mut collector = TcpCollector::new();
        host.proc("net/snmp", &snmp(1, 500, 0, 0, 0)).proc("net/netstat", &netstat(0));
        collector.collect(&host.context(0)).unwrap();
        host.proc("net/snmp", &snmp(1, 520, 5, 0, 0)).proc("net/netstat", &netstat(94));
        let samples = collector.collect(&host.context(10)).unwrap();
        assert!(!has(&samples, "net.tcp_retransmit_percent"));
        assert_close(value(&samples, "net.tcp_retransmits_per_second"), 0.5);
        host.proc("net/snmp", &snmp(1, 520, 6, 0, 0)).proc("net/netstat", &netstat(193));
        let samples = collector.collect(&host.context(20)).unwrap();
        assert_close(value(&samples, "net.tcp_retransmit_percent"), 1.0);
    }

    #[test]
    fn a_kernel_without_the_original_data_counter_has_no_percentage_and_says_so() {
        let host = FakeHost::new();
        let mut collector = TcpCollector::new();
        host.proc("net/snmp", &snmp(1, 500, 0, 0, 0))
            .proc("net/netstat", "TcpExt: SyncookiesSent\nTcpExt: 0\n");
        let context = host.context(0);
        collector.collect(&context).unwrap();
        assert_eq!(
            signals(&context),
            [("net.tcp_retransmit_percent".to_owned(), CapabilityState::Unsupported)]
        );
        host.proc("net/snmp", &snmp(1, 900, 40, 0, 0));
        let samples = collector.collect(&host.context(10)).unwrap();
        assert!(!has(&samples, "net.tcp_retransmit_percent"));
        assert_close(value(&samples, "net.tcp_retransmits_per_second"), 4.0);
    }

    #[test]
    fn a_missing_netstat_file_does_not_stop_the_other_series() {
        let host = FakeHost::new();
        host.proc("net/snmp", &snmp(7, 500, 0, 0, 0));
        let context = host.context(0);
        let samples = TcpCollector::new().collect(&context).unwrap();
        assert_close(value(&samples, "net.tcp_established"), 7.0);
        assert_eq!(
            signals(&context),
            [("net.tcp_retransmit_percent".to_owned(), CapabilityState::Unsupported)]
        );
    }

    #[test]
    fn a_decreasing_segment_counter_interrupts_the_percentage() {
        let host = FakeHost::new();
        let mut collector = TcpCollector::new();
        host.proc("net/snmp", &snmp(1, 500, 100, 0, 0)).proc("net/netstat", &netstat(50_000));
        collector.collect(&host.context(0)).unwrap();
        host.proc("net/snmp", &snmp(1, 500, 110, 0, 0)).proc("net/netstat", &netstat(100));
        let context = host.context(10);
        let samples = collector.collect(&context).unwrap();
        assert!(!has(&samples, "net.tcp_retransmit_percent"));
        assert_eq!(
            interruptions(&context),
            [("net.tcp_retransmit_percent".to_owned(), GapReason::CounterReset)]
        );
    }

    #[test]
    fn a_negative_established_sum_printed_as_unsigned_is_not_reported() {
        let host = FakeHost::new();
        host.proc("net/snmp", &snmp(u64::MAX - 2, 500, 0, 0, 0));
        let samples = TcpCollector::new().collect(&host.context(0)).unwrap();
        assert!(!has(&samples, "net.tcp_established"));
        host.proc("net/snmp", &snmp(i64::MAX.unsigned_abs(), 500, 0, 0, 0));
        let samples = TcpCollector::new().collect(&host.context(0)).unwrap();
        assert_close(value(&samples, "net.tcp_established"), 9.223_372_036_854_776e18);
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
