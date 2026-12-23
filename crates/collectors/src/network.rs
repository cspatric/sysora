use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use sysora_telemetry::{Labels, Sample};

use crate::buffer::SampleBuffer;
use crate::metric::{
    NET_LINK_UP, NET_RX_BYTES_PER_SECOND, NET_RX_DROPPED_PER_SECOND, NET_RX_ERRORS_PER_SECOND,
    NET_RX_PACKETS_PER_SECOND, NET_TX_BYTES_PER_SECOND, NET_TX_DROPPED_PER_SECOND,
    NET_TX_ERRORS_PER_SECOND, NET_TX_PACKETS_PER_SECOND,
};
use crate::parse::{owned, read_noted, read_text};
use crate::{CollectContext, CollectError, Collector, RateTracker};

const MIN_FIELDS: usize = 12;

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetworkSettings {
    pub exclude_names: Vec<String>,
    pub exclude_prefixes: Vec<String>,
    pub max_interfaces: usize,
}

impl Default for NetworkSettings {
    fn default() -> Self {
        Self {
            exclude_names: owned(&["lo"]),
            exclude_prefixes: owned(&[
                "veth",
                "docker",
                "br-",
                "cni",
                "flannel",
                "cali",
                "cilium",
                "lxc",
                "virbr",
                "tunl",
                "kube-",
                "weave",
                "vxlan",
                "nodelocaldns",
            ]),
            max_interfaces: 32,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct InterfaceCounters {
    rx_bytes: u64,
    rx_packets: u64,
    rx_errors: u64,
    rx_dropped: u64,
    tx_bytes: u64,
    tx_packets: u64,
    tx_errors: u64,
    tx_dropped: u64,
}

fn parse_line(line: &str) -> Option<(&str, InterfaceCounters)> {
    let (name, rest) = line.split_once(':')?;
    let fields: Vec<u64> =
        rest.split_whitespace().map(str::parse).collect::<Result<_, _>>().ok()?;
    if fields.len() < MIN_FIELDS {
        return None;
    }
    let field = |index: usize| fields.get(index).copied();
    let counters = InterfaceCounters {
        rx_bytes: field(0)?,
        rx_packets: field(1)?,
        rx_errors: field(2)?,
        rx_dropped: field(3)?,
        tx_bytes: field(8)?,
        tx_packets: field(9)?,
        tx_errors: field(10)?,
        tx_dropped: field(11)?,
    };
    Some((name.trim(), counters))
}

#[derive(Clone, Debug, Default)]
pub struct NetworkCollector {
    settings: NetworkSettings,
    rates: RateTracker,
}

impl NetworkCollector {
    pub fn new(settings: NetworkSettings) -> Self {
        Self { settings, rates: RateTracker::new() }
    }

    fn is_excluded(&self, name: &str) -> bool {
        self.settings.exclude_names.iter().any(|excluded| excluded == name)
            || self.settings.exclude_prefixes.iter().any(|prefix| name.starts_with(prefix.as_str()))
    }
}

fn link_state(operstate: &str) -> f64 {
    match operstate.trim() {
        "up" | "unknown" => 1.0,
        _ => 0.0,
    }
}

impl Collector for NetworkCollector {
    fn name(&self) -> &'static str {
        "network"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let path = context.paths.proc_path("net/dev");
        let text = read_text(&path)?;
        let mut interfaces: Vec<(&str, InterfaceCounters)> = text
            .lines()
            .filter_map(parse_line)
            .filter(|(name, _)| !self.is_excluded(name))
            .collect();
        context.notes().capped(interfaces.len().saturating_sub(self.settings.max_interfaces));
        interfaces.truncate(self.settings.max_interfaces);
        let mut buffer = SampleBuffer::new(context.at);
        for (name, counters) in &interfaces {
            let labels = Labels::single("interface", (*name).to_owned());
            let counted = [
                ("rx_bytes", counters.rx_bytes, &NET_RX_BYTES_PER_SECOND),
                ("tx_bytes", counters.tx_bytes, &NET_TX_BYTES_PER_SECOND),
                ("rx_packets", counters.rx_packets, &NET_RX_PACKETS_PER_SECOND),
                ("tx_packets", counters.tx_packets, &NET_TX_PACKETS_PER_SECOND),
                ("rx_errors", counters.rx_errors, &NET_RX_ERRORS_PER_SECOND),
                ("tx_errors", counters.tx_errors, &NET_TX_ERRORS_PER_SECOND),
                ("rx_dropped", counters.rx_dropped, &NET_RX_DROPPED_PER_SECOND),
                ("tx_dropped", counters.tx_dropped, &NET_TX_DROPPED_PER_SECOND),
            ];
            for (field, value, metric) in counted {
                let key = format!("{name}/{field}");
                let step = self.rates.rate(&key, value, context.elapsed);
                if let Some(rate) = context.settle(metric, &labels, step) {
                    buffer.labeled(metric, &labels, rate);
                }
            }
            let operstate = context.paths.sys_path(format!("class/net/{name}/operstate"));
            if let Some(state) =
                read_noted(context, &operstate, &NET_LINK_UP, &labels).ok().flatten()
            {
                buffer.labeled(&NET_LINK_UP, &labels, link_state(&state));
            }
        }
        let present: HashSet<&str> = interfaces.iter().map(|(name, _)| *name).collect();
        self.rates.retain(|key| {
            key.rsplit_once('/').is_some_and(|(interface, _)| present.contains(interface))
        });
        Ok(buffer.finish())
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::GapReason;

    use super::{NetworkCollector, NetworkSettings, parse_line};
    use crate::Collector;
    use crate::testing::{FakeHost, assert_close, count, has, interruptions, signals, value_where};

    fn net_dev(rows: &[(&str, [u64; 8])]) -> String {
        let header = "Inter-|   Receive                                                |  Transmit\n \
             face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n";
        let body: Vec<String> = rows
            .iter()
            .map(|(name, counters)| {
                let [
                    rx_bytes,
                    rx_packets,
                    rx_errors,
                    rx_dropped,
                    tx_bytes,
                    tx_packets,
                    tx_errors,
                    tx_dropped,
                ] = counters;
                format!(
                    "{name:>6}: {rx_bytes} {rx_packets} {rx_errors} {rx_dropped} 0 0 0 0 \
                     {tx_bytes} {tx_packets} {tx_errors} {tx_dropped} 0 0 0 0\n"
                )
            })
            .collect();
        format!("{header}{}", body.concat())
    }

    #[test]
    fn lines_are_parsed_even_without_a_space_after_the_colon() {
        let (name, counters) = parse_line("eth0:1234 10 1 2 0 0 0 0 5678 20 3 4 0 0 0 0").unwrap();
        assert_eq!(name, "eth0");
        assert_eq!(counters.rx_bytes, 1234);
        assert_eq!(counters.rx_dropped, 2);
        assert_eq!(counters.tx_bytes, 5678);
        assert_eq!(counters.tx_dropped, 4);
    }

    #[test]
    fn headers_and_short_lines_are_not_interfaces() {
        assert!(parse_line("Inter-|   Receive    |  Transmit").is_none());
        assert!(parse_line("eth0: 1 2 3").is_none());
        assert!(parse_line("eth0: a b c d e f g h i j k l").is_none());
    }

    #[test]
    fn later_rounds_report_exact_rates_and_link_state() {
        let host = FakeHost::new();
        host.proc("net/dev", &net_dev(&[("eth0", [1_000, 10, 0, 0, 2_000, 20, 0, 0])]))
            .sys("class/net/eth0/operstate", "up\n");
        let mut collector = NetworkCollector::default();
        let first = collector.collect(&host.context(0)).unwrap();
        assert_eq!(count(&first, "net.link_up"), 1);
        assert!(!has(&first, "net.rx_bytes_per_second"));
        host.proc("net/dev", &net_dev(&[("eth0", [11_000, 110, 5, 10, 22_000, 220, 15, 20])]));
        let samples = collector.collect(&host.context(10)).unwrap();
        let rate = |name: &str| value_where(&samples, name, "interface", "eth0");
        assert_close(rate("net.rx_bytes_per_second"), 1_000.0);
        assert_close(rate("net.tx_bytes_per_second"), 2_000.0);
        assert_close(rate("net.rx_packets_per_second"), 10.0);
        assert_close(rate("net.tx_packets_per_second"), 20.0);
        assert_close(rate("net.rx_errors_per_second"), 0.5);
        assert_close(rate("net.tx_errors_per_second"), 1.5);
        assert_close(rate("net.rx_dropped_per_second"), 1.0);
        assert_close(rate("net.tx_dropped_per_second"), 2.0);
        assert_close(rate("net.link_up"), 1.0);
    }

    #[test]
    fn a_counter_reset_interrupts_only_the_series_that_went_backwards() {
        let host = FakeHost::new();
        let mut collector = NetworkCollector::default();
        host.proc("net/dev", &net_dev(&[("eth0", [9_000, 90, 0, 0, 2_000, 20, 0, 0])]));
        collector.collect(&host.context(0)).unwrap();
        host.proc("net/dev", &net_dev(&[("eth0", [100, 95, 0, 0, 12_000, 120, 0, 0])]));
        let context = host.context(10);
        let samples = collector.collect(&context).unwrap();
        assert!(!has(&samples, "net.rx_bytes_per_second"));
        assert_close(
            value_where(&samples, "net.tx_bytes_per_second", "interface", "eth0"),
            1_000.0,
        );
        assert_eq!(
            interruptions(&context),
            [("net.rx_bytes_per_second".to_owned(), GapReason::CounterReset)]
        );
    }

    #[test]
    fn link_states_map_to_zero_or_one() {
        let host = FakeHost::new();
        host.proc(
            "net/dev",
            &net_dev(&[("eth0", [0; 8]), ("eth1", [0; 8]), ("wlan0", [0; 8]), ("eth2", [0; 8])]),
        )
        .sys("class/net/eth0/operstate", "up\n")
        .sys("class/net/eth1/operstate", "down\n")
        .sys("class/net/wlan0/operstate", "unknown\n");
        let samples = NetworkCollector::default().collect(&host.context(0)).unwrap();
        assert_close(value_where(&samples, "net.link_up", "interface", "eth0"), 1.0);
        assert_close(value_where(&samples, "net.link_up", "interface", "eth1"), 0.0);
        assert_close(value_where(&samples, "net.link_up", "interface", "wlan0"), 1.0);
        assert_eq!(count(&samples, "net.link_up"), 3);
    }

    #[test]
    fn virtual_and_loopback_interfaces_are_excluded_by_default() {
        let rows = [
            ("lo", [0; 8]),
            ("eth0", [0; 8]),
            ("veth1a2b", [0; 8]),
            ("docker0", [0; 8]),
            ("br-1234", [0; 8]),
            ("cali9", [0; 8]),
            ("ens5", [0; 8]),
        ];
        let host = FakeHost::new();
        host.proc("net/dev", &net_dev(&rows));
        let mut collector = NetworkCollector::default();
        collector.collect(&host.context(0)).unwrap();
        host.proc("net/dev", &net_dev(&rows));
        let samples = collector.collect(&host.context(10)).unwrap();
        assert_eq!(count(&samples, "net.rx_bytes_per_second"), 2);
        assert_close(value_where(&samples, "net.rx_bytes_per_second", "interface", "ens5"), 0.0);
    }

    #[test]
    fn the_interface_cap_keeps_the_first_interfaces() {
        let host = FakeHost::new();
        host.proc("net/dev", &net_dev(&[("eth0", [0; 8]), ("eth1", [0; 8])]));
        let settings = NetworkSettings { max_interfaces: 1, ..NetworkSettings::default() };
        let mut collector = NetworkCollector::new(settings);
        collector.collect(&host.context(0)).unwrap();
        let samples = collector.collect(&host.context(10)).unwrap();
        assert_eq!(count(&samples, "net.rx_bytes_per_second"), 1);
    }

    #[test]
    fn the_interfaces_the_cap_leaves_out_are_counted() {
        let host = FakeHost::new();
        host.proc("net/dev", &net_dev(&[("eth0", [0; 8]), ("eth1", [0; 8]), ("eth2", [0; 8])]));
        let settings = NetworkSettings { max_interfaces: 1, ..NetworkSettings::default() };
        let context = host.context(0);
        NetworkCollector::new(settings).collect(&context).unwrap();
        assert_eq!(context.notes().take_capped(), 2);
        let roomy = host.context(10);
        NetworkCollector::default().collect(&roomy).unwrap();
        assert_eq!(roomy.notes().take_capped(), 0);
    }

    #[test]
    fn counters_of_vanished_interfaces_are_forgotten() {
        let host = FakeHost::new();
        let mut collector = NetworkCollector::default();
        host.proc("net/dev", &net_dev(&[("eth0", [100; 8]), ("eth1", [100; 8])]));
        collector.collect(&host.context(0)).unwrap();
        host.proc("net/dev", &net_dev(&[("eth0", [200; 8])]));
        collector.collect(&host.context(10)).unwrap();
        host.proc("net/dev", &net_dev(&[("eth0", [300; 8]), ("eth1", [10; 8])]));
        let samples = collector.collect(&host.context(20)).unwrap();
        assert_eq!(count(&samples, "net.rx_bytes_per_second"), 1);
        assert!(samples.iter().all(|sample| sample.labels.get("interface") == Some("eth0")));
    }

    #[test]
    fn a_denied_link_state_is_reported_and_the_counters_survive() {
        let host = FakeHost::new();
        host.proc("net/dev", &net_dev(&[("eth0", [100; 8])]))
            .sys("class/net/eth0/operstate", "up\n");
        if !host.deny_sys("class/net/eth0/operstate") {
            return;
        }
        let mut collector = NetworkCollector::default();
        collector.collect(&host.context(0)).unwrap();
        let context = host.context(10);
        let samples = collector.collect(&context).unwrap();
        assert_eq!(count(&samples, "net.rx_bytes_per_second"), 1);
        assert!(!has(&samples, "net.link_up"));
        assert_eq!(
            signals(&context),
            [("net.link_up".to_owned(), sysora_telemetry::CapabilityState::Denied)]
        );
    }

    #[test]
    fn a_missing_file_is_unavailable() {
        let host = FakeHost::new();
        assert!(
            NetworkCollector::default().collect(&host.context(0)).unwrap_err().is_unavailable()
        );
    }
}
