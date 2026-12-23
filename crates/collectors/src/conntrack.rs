use std::path::Path;

use sysora_telemetry::{Labels, Sample};

use crate::buffer::SampleBuffer;
use crate::input::{degraded, missing};
use crate::optional_metric::{
    NET_CONNTRACK_DROP_PER_SECOND, NET_CONNTRACK_EARLY_DROP_PER_SECOND, NET_CONNTRACK_ENTRIES,
    NET_CONNTRACK_INSERT_FAILED_PER_SECOND, NET_CONNTRACK_INVALID_PER_SECOND,
};
use crate::parse::read_text;
use crate::percpu::{PerCpuRates, hex_rows};
use crate::{CollectContext, CollectError, Collector, Step};

const FILE: &str = "net/stat/nf_conntrack";

#[derive(Clone, Debug, Default)]
pub struct ConntrackCollector {
    rates: PerCpuRates,
}

impl ConntrackCollector {
    pub fn new() -> Self {
        Self::default()
    }
}

fn index_of(header: &str, name: &str) -> Option<usize> {
    header.split_whitespace().position(|column| column == name)
}

fn parse(path: &Path, text: &str) -> Result<(String, Vec<Vec<u32>>), CollectError> {
    let header = text.lines().next().unwrap_or_default().to_owned();
    let width = header.split_whitespace().count();
    if width == 0 {
        return Err(CollectError::parse(path, "there is no header line"));
    }
    Ok((header, hex_rows(path, text, 1, width)?))
}

impl Collector for ConntrackCollector {
    fn name(&self) -> &'static str {
        "conntrack"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let path = context.paths.proc_path(FILE);
        let mut buffer = SampleBuffer::new(context.at);
        let text = read_text(&path)?;
        let (header, rows) = match parse(&path, &text) {
            Ok(parsed) => parsed,
            Err(error) => {
                degraded(context, &error);
                return Ok(buffer.finish());
            }
        };
        match index_of(&header, "entries").and_then(|index| rows.first()?.get(index)) {
            Some(entries) => buffer.count(&NET_CONNTRACK_ENTRIES, u64::from(*entries)),
            None => missing(context, &NET_CONNTRACK_ENTRIES, "the header has no entries column"),
        }
        let columns = [
            ("insert_failed", &NET_CONNTRACK_INSERT_FAILED_PER_SECOND),
            ("drop", &NET_CONNTRACK_DROP_PER_SECOND),
            ("early_drop", &NET_CONNTRACK_EARLY_DROP_PER_SECOND),
            ("invalid", &NET_CONNTRACK_INVALID_PER_SECOND),
        ];
        let unlabeled = Labels::new();
        if let Step::Value(rates) = self.rates.rates(&rows, context.elapsed) {
            for (name, metric) in columns {
                match index_of(&header, name).and_then(|index| rates.get(index)) {
                    Some(rate) => {
                        if let Some(rate) = context.settle(metric, &unlabeled, Step::Value(*rate)) {
                            buffer.gauge(metric, rate);
                        }
                    }
                    None => missing(context, metric, format!("the header has no {name} column")),
                }
            }
        }
        Ok(buffer.finish())
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::{CapabilityState, GapReason};

    use super::ConntrackCollector;
    use crate::Collector;
    use crate::testing::{FakeHost, degradations, has, interruptions, signals, value};

    const NEW: &str = "entries  clashres found new invalid ignore delete chainlength insert insert_failed drop early_drop icmp_error  expect_new expect_create expect_delete search_restart\n";
    const OLD: &str = "entries  searched found new invalid ignore delete delete_list insert insert_failed drop early_drop icmp_error  expect_new expect_create expect_delete search_restart\n";

    fn row(entries: u32, invalid: u32, insert_failed: u32, drop: u32, early_drop: u32) -> String {
        format!(
            "{entries:08x}  00000000 00000000 00000000 {invalid:08x} 00000000 00000000 00000000 00000000 {insert_failed:08x} {drop:08x} {early_drop:08x} 00000000  00000000 00000000 00000000 00000000\n"
        )
    }

    #[test]
    fn the_entries_are_a_gauge_and_the_failures_are_summed_rates_over_the_cpus() {
        let host = FakeHost::new();
        host.proc(
            "net/stat/nf_conntrack",
            &format!("{NEW}{}{}", row(100, 0, 0, 0, 0), row(100, 0, 0, 0, 0)),
        );
        let mut collector = ConntrackCollector::new();
        let first = collector.collect(&host.context(0)).unwrap();
        assert_eq!(first.len(), 1);
        assert!((value(&first, "net.conntrack_entries") - 100.0).abs() < 1e-9);
        host.proc(
            "net/stat/nf_conntrack",
            &format!("{NEW}{}{}", row(120, 10, 20, 30, 40), row(120, 10, 0, 10, 0)),
        );
        let second = collector.collect(&host.context(10)).unwrap();
        assert!((value(&second, "net.conntrack_entries") - 120.0).abs() < 1e-9);
        assert!((value(&second, "net.conntrack_invalid_per_second") - 2.0).abs() < 1e-9);
        assert!((value(&second, "net.conntrack_insert_failed_per_second") - 2.0).abs() < 1e-9);
        assert!((value(&second, "net.conntrack_drop_per_second") - 4.0).abs() < 1e-9);
        assert!((value(&second, "net.conntrack_early_drop_per_second") - 4.0).abs() < 1e-9);
    }

    #[test]
    fn older_kernels_with_other_column_names_work_by_header() {
        let host = FakeHost::new();
        host.proc("net/stat/nf_conntrack", &format!("{OLD}{}", row(5, 0, 0, 0, 0)));
        let mut collector = ConntrackCollector::new();
        collector.collect(&host.context(0)).unwrap();
        host.proc("net/stat/nf_conntrack", &format!("{OLD}{}", row(6, 0, 0, 100, 0)));
        let samples = collector.collect(&host.context(10)).unwrap();
        assert!((value(&samples, "net.conntrack_drop_per_second") - 10.0).abs() < 1e-9);
    }

    #[test]
    fn a_host_without_the_module_is_unsupported() {
        let host = FakeHost::new();
        let error = ConntrackCollector::new().collect(&host.context(0)).unwrap_err();
        assert_eq!(error.capability().0, CapabilityState::Unsupported);
    }

    #[test]
    fn a_missing_column_is_unsupported_and_the_others_are_reported() {
        let host = FakeHost::new();
        host.proc("net/stat/nf_conntrack", "entries drop\n00000001 00000000\n");
        let mut collector = ConntrackCollector::new();
        collector.collect(&host.context(0)).unwrap();
        host.proc("net/stat/nf_conntrack", "entries drop\n00000001 0000000a\n");
        let context = host.context(10);
        let samples = collector.collect(&context).unwrap();
        assert!((value(&samples, "net.conntrack_drop_per_second") - 1.0).abs() < 1e-9);
        assert!(!has(&samples, "net.conntrack_invalid_per_second"));
        assert_eq!(signals(&context).len(), 3);
    }

    #[test]
    fn a_damaged_file_degrades_the_round() {
        let host = FakeHost::new();
        host.proc("net/stat/nf_conntrack", &format!("{NEW}0000zz\n"));
        let context = host.context(0);
        assert_eq!(ConntrackCollector::new().collect(&context).unwrap(), Vec::new());
        assert_eq!(degradations(&context).len(), 1);
    }

    #[test]
    fn a_wrapped_cpu_counter_is_not_a_reset() {
        let host = FakeHost::new();
        host.proc("net/stat/nf_conntrack", &format!("{NEW}{}", row(1, 0, 0, u32::MAX - 4, 0)));
        let mut collector = ConntrackCollector::new();
        collector.collect(&host.context(0)).unwrap();
        host.proc("net/stat/nf_conntrack", &format!("{NEW}{}", row(1, 0, 0, 5, 0)));
        let context = host.context(10);
        let samples = collector.collect(&context).unwrap();
        assert!((value(&samples, "net.conntrack_drop_per_second") - 1.0).abs() < 1e-9);
        assert_eq!(interruptions(&context), Vec::<(String, GapReason)>::new());
    }

    #[test]
    fn the_collector_goes_by_its_configuration_name() {
        assert_eq!(ConntrackCollector::new().name(), "conntrack");
    }
}
