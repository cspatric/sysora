use sysora_telemetry::{Labels, Metric, Sample};

use crate::buffer::SampleBuffer;
use crate::input::{Input, degraded, missing};
use crate::net_table::Table;
use crate::optional_metric::{
    NET_IP_IN_CSUM_ERRORS_PER_SECOND, NET_IP_IN_NO_ROUTES_PER_SECOND, NET_SOFTNET_BACKLOG_MAX,
    NET_SOFTNET_DROPPED_PER_SECOND, NET_SOFTNET_PROCESSED_PER_SECOND,
    NET_SOFTNET_TIME_SQUEEZED_PER_SECOND, NET_TCP_ABORT_ON_MEMORY_PER_SECOND,
    NET_TCP_BACKLOG_DROPS_PER_SECOND, NET_TCP_LISTEN_DROPS_PER_SECOND,
    NET_TCP_LISTEN_OVERFLOWS_PER_SECOND, NET_TCP_MEMORY_PRESSURES_PER_SECOND,
    NET_TCP_RCVQ_DROPS_PER_SECOND, NET_TCP_SYNCOOKIES_SENT_PER_SECOND, NET_TCP_TIMEOUTS_PER_SECOND,
    NET_UDP_IN_ERRORS_PER_SECOND, NET_UDP_RCVBUF_ERRORS_PER_SECOND,
    NET_UDP_SNDBUF_ERRORS_PER_SECOND,
};
use crate::percpu::{PerCpuRates, hex_rows};
use crate::{CollectContext, CollectError, Collector, RateTracker, Step};

const SOFTNET_FILE: &str = "net/softnet_stat";
const SOFTNET_BACKLOG_COLUMN: usize = 11;

type Column<'a> = (&'a str, &'a str, &'a Metric);

#[derive(Clone, Debug, Default)]
pub struct NetworkDepthCollector {
    rates: RateTracker,
    softnet: PerCpuRates,
}

impl NetworkDepthCollector {
    pub fn new() -> Self {
        Self::default()
    }

    fn counters(
        &mut self,
        context: &CollectContext<'_>,
        buffer: &mut SampleBuffer,
        file: &str,
        columns: &[Column<'_>],
    ) -> bool {
        let path = context.paths.proc_path(file);
        let metrics: Vec<&Metric> = columns.iter().map(|column| column.2).collect();
        let input = match Input::read(&path) {
            Ok(input) => input,
            Err(error) => {
                degraded(context, &error);
                return true;
            }
        };
        let Some(text) = input.text(context, &path, &metrics) else { return false };
        let table = match Table::parse(&path, &text) {
            Ok(table) => table,
            Err(error) => {
                degraded(context, &error);
                return true;
            }
        };
        let unlabeled = Labels::new();
        for &(section, column, metric) in columns {
            let Some(value) = table.get(section, column) else {
                missing(
                    context,
                    metric,
                    format!("this kernel does not print {section} {column} in /proc/{file}"),
                );
                continue;
            };
            let step =
                self.rates.rate(&format!("{file}:{section}:{column}"), value, context.elapsed);
            if let Some(rate) = context.settle(metric, &unlabeled, step) {
                buffer.gauge(metric, rate);
            }
        }
        true
    }

    fn softnet(&mut self, context: &CollectContext<'_>, buffer: &mut SampleBuffer) -> bool {
        let path = context.paths.proc_path(SOFTNET_FILE);
        let metrics = [
            &NET_SOFTNET_PROCESSED_PER_SECOND,
            &NET_SOFTNET_DROPPED_PER_SECOND,
            &NET_SOFTNET_TIME_SQUEEZED_PER_SECOND,
            &NET_SOFTNET_BACKLOG_MAX,
        ];
        let input = match Input::read(&path) {
            Ok(input) => input,
            Err(error) => {
                degraded(context, &error);
                return true;
            }
        };
        let Some(text) = input.text(context, &path, &metrics) else { return false };
        let rows = match hex_rows(&path, &text, 0, 3) {
            Ok(rows) => rows,
            Err(error) => {
                degraded(context, &error);
                return true;
            }
        };
        if let Step::Value(rates) = self.softnet.rates(&rows, context.elapsed) {
            for (metric, rate) in metrics.into_iter().zip(rates) {
                buffer.gauge(metric, rate);
            }
        }
        match backlog_max(&text) {
            Some(backlog) => buffer.count(&NET_SOFTNET_BACKLOG_MAX, u64::from(backlog)),
            None => missing(
                context,
                &NET_SOFTNET_BACKLOG_MAX,
                "this kernel does not print the backlog length in /proc/net/softnet_stat",
            ),
        }
        true
    }
}

fn backlog_max(text: &str) -> Option<u32> {
    let mut longest = None;
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let token = line.split_whitespace().nth(SOFTNET_BACKLOG_COLUMN)?;
        let length = u32::from_str_radix(token, 16).ok()?;
        longest = Some(longest.map_or(length, |known: u32| known.max(length)));
    }
    longest
}

impl Collector for NetworkDepthCollector {
    fn name(&self) -> &'static str {
        "network-depth"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let mut buffer = SampleBuffer::new(context.at);
        let mut read = self.counters(
            context,
            &mut buffer,
            "net/snmp",
            &[
                ("Udp", "InErrors", &NET_UDP_IN_ERRORS_PER_SECOND),
                ("Udp", "RcvbufErrors", &NET_UDP_RCVBUF_ERRORS_PER_SECOND),
                ("Udp", "SndbufErrors", &NET_UDP_SNDBUF_ERRORS_PER_SECOND),
            ],
        );
        read |= self.counters(
            context,
            &mut buffer,
            "net/netstat",
            &[
                ("TcpExt", "ListenOverflows", &NET_TCP_LISTEN_OVERFLOWS_PER_SECOND),
                ("TcpExt", "ListenDrops", &NET_TCP_LISTEN_DROPS_PER_SECOND),
                ("TcpExt", "TCPTimeouts", &NET_TCP_TIMEOUTS_PER_SECOND),
                ("TcpExt", "TCPBacklogDrop", &NET_TCP_BACKLOG_DROPS_PER_SECOND),
                ("TcpExt", "TCPAbortOnMemory", &NET_TCP_ABORT_ON_MEMORY_PER_SECOND),
                ("TcpExt", "TCPMemoryPressures", &NET_TCP_MEMORY_PRESSURES_PER_SECOND),
                ("TcpExt", "TCPRcvQDrop", &NET_TCP_RCVQ_DROPS_PER_SECOND),
                ("TcpExt", "SyncookiesSent", &NET_TCP_SYNCOOKIES_SENT_PER_SECOND),
                ("IpExt", "InNoRoutes", &NET_IP_IN_NO_ROUTES_PER_SECOND),
                ("IpExt", "InCsumErrors", &NET_IP_IN_CSUM_ERRORS_PER_SECOND),
            ],
        );
        read |= self.softnet(context, &mut buffer);
        if !read {
            return Err(CollectError::Unsupported(
                "/proc/net/snmp, netstat and softnet_stat are all missing".to_owned(),
            ));
        }
        Ok(buffer.finish())
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write;

    use sysora_telemetry::{CapabilityState, GapReason};

    use super::{NetworkDepthCollector, backlog_max};
    use crate::Collector;
    use crate::testing::{FakeHost, has, interruptions, signals, value};

    fn snmp(in_errors: u64, rcvbuf: u64, sndbuf: u64) -> String {
        format!(
            "Ip: Forwarding DefaultTTL\nIp: 1 64\nUdp: InDatagrams NoPorts InErrors OutDatagrams RcvbufErrors SndbufErrors\nUdp: 9 9 {in_errors} 9 {rcvbuf} {sndbuf}\n"
        )
    }

    fn netstat(scale: u64) -> String {
        format!(
            "TcpExt: SyncookiesSent ListenOverflows ListenDrops TCPTimeouts TCPBacklogDrop TCPAbortOnMemory TCPMemoryPressures TCPRcvQDrop\nTcpExt: {} {} {} {} {} {} {} {}\nIpExt: InNoRoutes InCsumErrors\nIpExt: {} {}\n",
            scale,
            2 * scale,
            3 * scale,
            4 * scale,
            5 * scale,
            6 * scale,
            7 * scale,
            8 * scale,
            9 * scale,
            10 * scale
        )
    }

    fn softnet(rows: &[[u32; 3]], backlog: u32) -> String {
        let mut text = String::new();
        for (index, row) in rows.iter().enumerate() {
            writeln!(
                text,
                "{:08x} {:08x} {:08x} 00000000 00000000 00000000 00000000 00000000 00000000 00000000 00000000 {:08x} {index:08x} 00000000 00000000",
                row[0], row[1], row[2], backlog + u32::try_from(index).unwrap()
            )
            .unwrap();
        }
        text
    }

    fn host(scale: u64, rows: &[[u32; 3]]) -> FakeHost {
        let host = FakeHost::new();
        write(&host, scale, rows);
        host
    }

    fn write(host: &FakeHost, scale: u64, rows: &[[u32; 3]]) {
        host.proc("net/snmp", &snmp(scale, 2 * scale, 3 * scale));
        host.proc("net/netstat", &netstat(scale));
        host.proc("net/softnet_stat", &softnet(rows, 5));
    }

    #[test]
    fn the_first_round_has_no_rates_and_the_second_gives_every_counter_per_second() {
        let host = host(0, &[[0, 0, 0], [0, 0, 0]]);
        let mut collector = NetworkDepthCollector::new();
        let first = collector.collect(&host.context(0)).unwrap();
        assert_eq!(first.len(), 1);
        write(&host, 10, &[[100, 20, 10], [100, 0, 0]]);
        let second = collector.collect(&host.context(10)).unwrap();
        assert_eq!(second.len(), 17);
        assert!((value(&second, "net.udp_in_errors_per_second") - 1.0).abs() < 1e-9);
        assert!((value(&second, "net.udp_rcvbuf_errors_per_second") - 2.0).abs() < 1e-9);
        assert!((value(&second, "net.udp_sndbuf_errors_per_second") - 3.0).abs() < 1e-9);
        assert!((value(&second, "net.tcp_syncookies_sent_per_second") - 1.0).abs() < 1e-9);
        assert!((value(&second, "net.tcp_listen_overflows_per_second") - 2.0).abs() < 1e-9);
        assert!((value(&second, "net.tcp_listen_drops_per_second") - 3.0).abs() < 1e-9);
        assert!((value(&second, "net.tcp_timeouts_per_second") - 4.0).abs() < 1e-9);
        assert!((value(&second, "net.tcp_backlog_drops_per_second") - 5.0).abs() < 1e-9);
        assert!((value(&second, "net.tcp_abort_on_memory_per_second") - 6.0).abs() < 1e-9);
        assert!((value(&second, "net.tcp_memory_pressures_per_second") - 7.0).abs() < 1e-9);
        assert!((value(&second, "net.tcp_rcvq_drops_per_second") - 8.0).abs() < 1e-9);
        assert!((value(&second, "net.ip_in_no_routes_per_second") - 9.0).abs() < 1e-9);
        assert!((value(&second, "net.ip_in_csum_errors_per_second") - 10.0).abs() < 1e-9);
        assert!((value(&second, "net.softnet_processed_per_second") - 20.0).abs() < 1e-9);
        assert!((value(&second, "net.softnet_dropped_per_second") - 2.0).abs() < 1e-9);
        assert!((value(&second, "net.softnet_time_squeezed_per_second") - 1.0).abs() < 1e-9);
        assert!((value(&second, "net.softnet_backlog_max") - 6.0).abs() < 1e-9);
    }

    #[test]
    fn a_host_without_any_of_the_files_is_unsupported() {
        let host = FakeHost::new();
        let mut collector = NetworkDepthCollector::new();
        let error = collector.collect(&host.context(0)).unwrap_err();
        assert_eq!(error.capability().0, CapabilityState::Unsupported);
    }

    #[test]
    fn a_column_the_kernel_does_not_print_is_unsupported_and_the_others_are_reported() {
        let host = host(0, &[[0, 0, 0]]);
        host.proc("net/netstat", "TcpExt: ListenDrops\nTcpExt: 0\n");
        let mut collector = NetworkDepthCollector::new();
        collector.collect(&host.context(0)).unwrap();
        host.proc("net/netstat", "TcpExt: ListenDrops\nTcpExt: 50\n");
        let context = host.context(10);
        let samples = collector.collect(&context).unwrap();
        assert!((value(&samples, "net.tcp_listen_drops_per_second") - 5.0).abs() < 1e-9);
        assert!(!has(&samples, "net.tcp_timeouts_per_second"));
        let noted = signals(&context);
        assert!(
            noted.contains(&(
                "net.tcp_timeouts_per_second".to_owned(),
                CapabilityState::Unsupported
            ))
        );
        assert!(!noted.iter().any(|(name, _)| name == "net.tcp_listen_drops_per_second"));
    }

    #[test]
    fn a_counter_that_goes_backwards_is_a_reset_and_gives_no_value() {
        let host = host(10, &[[0, 0, 0]]);
        let mut collector = NetworkDepthCollector::new();
        collector.collect(&host.context(0)).unwrap();
        write(&host, 1, &[[0, 0, 0]]);
        let context = host.context(10);
        let samples = collector.collect(&context).unwrap();
        assert!(!has(&samples, "net.udp_rcvbuf_errors_per_second"));
        let gaps = interruptions(&context);
        assert!(
            gaps.contains(&(
                "net.udp_rcvbuf_errors_per_second".to_owned(),
                GapReason::CounterReset
            ))
        );
    }

    #[test]
    fn a_damaged_snmp_file_degrades_the_round_and_the_other_files_are_still_read() {
        let host = host(0, &[[0, 0, 0]]);
        host.proc("net/snmp", "Udp: A B\nUdp: 1\n");
        let mut collector = NetworkDepthCollector::new();
        let context = host.context(0);
        let samples = collector.collect(&context).unwrap();
        assert!(has(&samples, "net.softnet_backlog_max"));
        assert_eq!(crate::testing::degradations(&context).len(), 1);
    }

    #[test]
    fn a_per_cpu_counter_that_wraps_is_not_a_reset() {
        let host = host(0, &[[u32::MAX - 9, 0, 0]]);
        let mut collector = NetworkDepthCollector::new();
        collector.collect(&host.context(0)).unwrap();
        write(&host, 0, &[[10, 0, 0]]);
        let context = host.context(10);
        let samples = collector.collect(&context).unwrap();
        assert!((value(&samples, "net.softnet_processed_per_second") - 2.0).abs() < 1e-9);
        assert_eq!(interruptions(&context), Vec::new());
    }

    #[test]
    fn a_cpu_that_goes_offline_rebases_the_softnet_rates() {
        let host = host(0, &[[0, 0, 0], [0, 0, 0]]);
        let mut collector = NetworkDepthCollector::new();
        collector.collect(&host.context(0)).unwrap();
        write(&host, 0, &[[50, 0, 0]]);
        let samples = collector.collect(&host.context(10)).unwrap();
        assert!(!has(&samples, "net.softnet_processed_per_second"));
        write(&host, 0, &[[150, 0, 0]]);
        let samples = collector.collect(&host.context(20)).unwrap();
        assert!((value(&samples, "net.softnet_processed_per_second") - 10.0).abs() < 1e-9);
    }

    #[test]
    fn an_old_softnet_file_without_the_backlog_column_has_no_backlog_value() {
        let host = host(0, &[[0, 0, 0]]);
        host.proc(
            "net/softnet_stat",
            "00000001 00000002 00000003 00000000 00000000 00000000 00000000 00000000 00000000\n",
        );
        let mut collector = NetworkDepthCollector::new();
        let context = host.context(0);
        let samples = collector.collect(&context).unwrap();
        assert!(!has(&samples, "net.softnet_backlog_max"));
        assert!(
            signals(&context)
                .contains(&("net.softnet_backlog_max".to_owned(), CapabilityState::Unsupported))
        );
    }

    #[test]
    fn the_backlog_is_the_longest_one_over_the_cpus() {
        let text = softnet(&[[0, 0, 0], [0, 0, 0], [0, 0, 0]], 100);
        assert_eq!(backlog_max(&text), Some(102));
        assert_eq!(backlog_max(""), None);
        assert_eq!(backlog_max("1 2 3\n"), None);
    }

    #[test]
    fn the_collector_goes_by_its_configuration_name() {
        assert_eq!(NetworkDepthCollector::new().name(), "network-depth");
    }
}
