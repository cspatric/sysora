use std::path::Path;

use sysora_telemetry::{CapabilityState, Labels, Metric, Reason, ReasonCode, Sample};

use crate::buffer::SampleBuffer;
use crate::metric::{
    PRESSURE_FULL_AVG10, PRESSURE_FULL_AVG60, PRESSURE_FULL_AVG300, PRESSURE_FULL_STALL_PERCENT,
    PRESSURE_SOME_AVG10, PRESSURE_SOME_AVG60, PRESSURE_SOME_AVG300, PRESSURE_SOME_STALL_PERCENT,
};
use crate::parse::{parse_number, read_text};
use crate::{CollectContext, CollectError, Collector, RateTracker};

const MICROS_PER_PERCENT_SECOND: f64 = 10_000.0;
const CPU: &str = "cpu";

#[derive(Clone, Copy, Debug)]
struct Resource {
    name: &'static str,
    some_key: &'static str,
    full_key: &'static str,
}

const RESOURCES: [Resource; 3] = [
    Resource { name: CPU, some_key: "cpu.some", full_key: "cpu.full" },
    Resource { name: "memory", some_key: "memory.some", full_key: "memory.full" },
    Resource { name: "io", some_key: "io.some", full_key: "io.full" },
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PressureLine {
    pub(crate) avg10: f64,
    pub(crate) avg60: f64,
    pub(crate) avg300: f64,
    pub(crate) total_micros: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Pressure {
    pub(crate) some: Option<PressureLine>,
    pub(crate) full: Option<PressureLine>,
}

pub(crate) fn parse_pressure(path: &Path, text: &str) -> Result<Pressure, CollectError> {
    let mut pressure = Pressure::default();
    for line in text.lines() {
        let mut tokens = line.split_whitespace();
        let slot = match tokens.next() {
            Some("some") => &mut pressure.some,
            Some("full") => &mut pressure.full,
            _ => continue,
        };
        *slot = Some(parse_line(path, tokens)?);
    }
    if pressure.some.is_none() && pressure.full.is_none() {
        return Err(CollectError::parse(path, "neither a some nor a full line"));
    }
    Ok(pressure)
}

fn parse_line<'a>(
    path: &Path,
    tokens: impl Iterator<Item = &'a str>,
) -> Result<PressureLine, CollectError> {
    let mut avg10 = None;
    let mut avg60 = None;
    let mut avg300 = None;
    let mut total_micros = None;
    for token in tokens {
        let Some((key, value)) = token.split_once('=') else { continue };
        if key == "total" {
            total_micros = Some(parse_number::<u64>(path, key, value)?);
            continue;
        }
        let slot = match key {
            "avg10" => &mut avg10,
            "avg60" => &mut avg60,
            "avg300" => &mut avg300,
            _ => continue,
        };
        let average = parse_number::<f64>(path, key, value)?;
        if !(0.0..=100.0).contains(&average) {
            return Err(CollectError::parse(path, format!("{key} is not a percentage: {value}")));
        }
        *slot = Some(average);
    }
    match (avg10, avg60, avg300) {
        (Some(avg10), Some(avg60), Some(avg300)) => {
            Ok(PressureLine { avg10, avg60, avg300, total_micros })
        }
        _ => Err(CollectError::parse(path, "a line lacks avg10, avg60 or avg300")),
    }
}

pub(crate) fn stall_percent(micros_per_second: f64) -> f64 {
    (micros_per_second / MICROS_PER_PERCENT_SECOND).clamp(0.0, 100.0)
}

fn note_unreadable(context: &CollectContext<'_>, labels: &Labels, error: &CollectError) {
    let (state, code) = error.capability();
    let reason = Reason::new(code, error.to_string());
    for metric in [
        &PRESSURE_SOME_AVG10,
        &PRESSURE_SOME_AVG60,
        &PRESSURE_SOME_AVG300,
        &PRESSURE_SOME_STALL_PERCENT,
        &PRESSURE_FULL_AVG10,
        &PRESSURE_FULL_AVG60,
        &PRESSURE_FULL_AVG300,
        &PRESSURE_FULL_STALL_PERCENT,
    ] {
        context.notes().signal(metric, labels, state, reason.clone());
    }
}

fn note_undefined_full(context: &CollectContext<'_>, labels: &Labels) {
    let reason = Reason::new(
        ReasonCode::UndefinedByKernel,
        "the kernel documents full cpu pressure as undefined at the system level and prints zeros \
         only for compatibility",
    );
    for metric in [
        &PRESSURE_FULL_AVG10,
        &PRESSURE_FULL_AVG60,
        &PRESSURE_FULL_AVG300,
        &PRESSURE_FULL_STALL_PERCENT,
    ] {
        context.notes().signal(metric, labels, CapabilityState::Unsupported, reason.clone());
    }
}

fn note_missing_total(context: &CollectContext<'_>, metric: &Metric, labels: &Labels) {
    let reason = Reason::new(
        ReasonCode::NotPresent,
        "the pressure line prints no total, so the stall of an interval cannot be computed",
    );
    context.notes().signal(metric, labels, CapabilityState::Unsupported, reason);
}

#[derive(Clone, Debug, Default)]
pub struct PressureCollector {
    rates: RateTracker,
}

impl PressureCollector {
    pub fn new() -> Self {
        Self::default()
    }

    fn stall(
        &mut self,
        context: &CollectContext<'_>,
        metric: &Metric,
        labels: &Labels,
        key: &str,
        total_micros: Option<u64>,
    ) -> Option<f64> {
        let Some(total) = total_micros else {
            self.rates.forget(key);
            note_missing_total(context, metric, labels);
            return None;
        };
        let step = self.rates.rate(key, total, context.elapsed);
        context.settle(metric, labels, step).map(stall_percent)
    }
}

impl Collector for PressureCollector {
    fn name(&self) -> &'static str {
        "pressure"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let mut buffer = SampleBuffer::new(context.at);
        let mut readable = 0;
        let mut first_error = None;
        for resource in RESOURCES {
            let path = context.paths.proc_path(format!("pressure/{}", resource.name));
            let labels = Labels::single("resource", resource.name);
            let parsed = read_text(&path).and_then(|text| parse_pressure(&path, &text));
            let pressure = match parsed {
                Ok(pressure) => pressure,
                Err(error) => {
                    note_unreadable(context, &labels, &error);
                    self.rates.forget(resource.some_key);
                    self.rates.forget(resource.full_key);
                    first_error.get_or_insert(error);
                    continue;
                }
            };
            readable += 1;
            if let Some(some) = pressure.some {
                buffer.labeled(&PRESSURE_SOME_AVG10, &labels, some.avg10);
                buffer.labeled(&PRESSURE_SOME_AVG60, &labels, some.avg60);
                buffer.labeled(&PRESSURE_SOME_AVG300, &labels, some.avg300);
                let metric = &PRESSURE_SOME_STALL_PERCENT;
                if let Some(percent) =
                    self.stall(context, metric, &labels, resource.some_key, some.total_micros)
                {
                    buffer.labeled(metric, &labels, percent);
                }
            }
            if resource.name == CPU {
                note_undefined_full(context, &labels);
            } else if let Some(full) = pressure.full {
                buffer.labeled(&PRESSURE_FULL_AVG10, &labels, full.avg10);
                buffer.labeled(&PRESSURE_FULL_AVG60, &labels, full.avg60);
                buffer.labeled(&PRESSURE_FULL_AVG300, &labels, full.avg300);
                let metric = &PRESSURE_FULL_STALL_PERCENT;
                if let Some(percent) =
                    self.stall(context, metric, &labels, resource.full_key, full.total_micros)
                {
                    buffer.labeled(metric, &labels, percent);
                }
            }
        }
        match first_error {
            Some(error) if readable == 0 => Err(error),
            _ => Ok(buffer.finish()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use sysora_telemetry::{CapabilityState, GapReason};

    use super::{PressureCollector, parse_pressure};
    use crate::Collector;
    use crate::testing::{FakeHost, assert_close, count, has, interruptions, signals, value_where};

    const MEMORY: &str = "\
some avg10=1.50 avg60=0.75 avg300=0.25 total=123456
full avg10=0.50 avg60=0.20 avg300=0.10 total=9876
";
    const CPU: &str = "some avg10=12.00 avg60=8.00 avg300=4.00 total=555\n";

    #[test]
    fn parses_some_and_full_lines() {
        let pressure = parse_pressure(Path::new("/proc/pressure/memory"), MEMORY).unwrap();
        assert_close(pressure.some.unwrap().avg60, 0.75);
        assert_close(pressure.full.unwrap().avg300, 0.10);
    }

    #[test]
    fn parses_the_total_of_each_line() {
        let pressure = parse_pressure(Path::new("/proc/pressure/memory"), MEMORY).unwrap();
        assert_eq!(pressure.some.unwrap().total_micros, Some(123_456));
        assert_eq!(pressure.full.unwrap().total_micros, Some(9_876));
    }

    #[test]
    fn a_line_without_a_total_still_parses() {
        let path = Path::new("/proc/pressure/cpu");
        let pressure = parse_pressure(path, "some avg10=1.00 avg60=2.00 avg300=3.00\n").unwrap();
        assert_eq!(pressure.some.unwrap().total_micros, None);
    }

    #[test]
    fn a_total_that_is_not_an_unsigned_integer_is_a_parse_error() {
        let path = Path::new("/proc/pressure/io");
        for total in ["abc", "-1", "1.5", ""] {
            let line = format!("some avg10=1 avg60=2 avg300=3 total={total}");
            assert!(parse_pressure(path, &line).is_err(), "{total}");
        }
    }

    #[test]
    fn a_missing_full_line_is_fine() {
        let pressure = parse_pressure(Path::new("/proc/pressure/cpu"), CPU).unwrap();
        assert!(pressure.full.is_none());
        assert_close(pressure.some.unwrap().avg10, 12.0);
    }

    #[test]
    fn malformed_lines_are_parse_errors() {
        let path = Path::new("/proc/pressure/io");
        assert!(parse_pressure(path, "some avg10=x avg60=0 avg300=0 total=0").is_err());
        assert!(parse_pressure(path, "some avg10=1 avg60=2 total=0").is_err());
        assert!(parse_pressure(path, "").is_err());
        assert!(parse_pressure(path, "unrelated line").is_err());
    }

    #[test]
    fn reports_each_resource_with_a_label() {
        let host = FakeHost::new();
        host.proc("pressure/memory", MEMORY).proc("pressure/cpu", CPU).proc("pressure/io", MEMORY);
        let samples = PressureCollector::new().collect(&host.context(0)).unwrap();
        assert_close(value_where(&samples, "pressure.some_avg10", "resource", "cpu"), 12.0);
        assert_close(value_where(&samples, "pressure.some_avg10", "resource", "memory"), 1.5);
        assert_close(value_where(&samples, "pressure.full_avg60", "resource", "io"), 0.2);
        assert_eq!(count(&samples, "pressure.some_avg300"), 3);
        assert_eq!(count(&samples, "pressure.full_avg10"), 2);
        assert_close(value_where(&samples, "pressure.full_avg10", "resource", "memory"), 0.5);
    }

    #[test]
    fn the_system_level_cpu_full_line_is_never_emitted() {
        let host = FakeHost::new();
        host.proc(
            "pressure/cpu",
            "some avg10=12.00 avg60=8.00 avg300=4.00 total=555\n\
             full avg10=0.00 avg60=0.00 avg300=0.00 total=0\n",
        )
        .proc("pressure/memory", MEMORY)
        .proc("pressure/io", MEMORY);
        let context = host.context(0);
        let samples = PressureCollector::new().collect(&context).unwrap();
        assert_eq!(count(&samples, "pressure.full_avg10"), 2);
        assert_close(value_where(&samples, "pressure.full_avg10", "resource", "memory"), 0.5);
        assert!(!samples.iter().any(|sample| sample.metric.name().starts_with("pressure.full")
            && sample.labels.get("resource") == Some("cpu")));
        assert_eq!(
            signals(&context),
            [
                ("pressure.full_avg10".to_owned(), CapabilityState::Unsupported),
                ("pressure.full_avg60".to_owned(), CapabilityState::Unsupported),
                ("pressure.full_avg300".to_owned(), CapabilityState::Unsupported),
                ("pressure.full_stall_percent".to_owned(), CapabilityState::Unsupported),
            ]
        );
    }

    #[test]
    fn a_resource_that_is_missing_is_skipped() {
        let host = FakeHost::new();
        host.proc("pressure/cpu", CPU);
        let samples = PressureCollector::new().collect(&host.context(0)).unwrap();
        assert!(has(&samples, "pressure.some_avg10"));
        assert_eq!(count(&samples, "pressure.some_avg10"), 1);
    }

    #[test]
    fn no_pressure_files_means_unavailable() {
        let host = FakeHost::new();
        let error = PressureCollector::new().collect(&host.context(0)).unwrap_err();
        assert!(error.is_unavailable());
    }

    #[test]
    fn a_malformed_file_does_not_hide_the_other_resources() {
        let host = FakeHost::new();
        host.proc("pressure/cpu", CPU).proc("pressure/memory", "garbage\n");
        let context = host.context(0);
        let samples = PressureCollector::new().collect(&context).unwrap();
        assert_close(value_where(&samples, "pressure.some_avg10", "resource", "cpu"), 12.0);
        assert_eq!(count(&samples, "pressure.some_avg10"), 1);
        let states: Vec<CapabilityState> =
            signals(&context).into_iter().map(|(_, state)| state).collect();
        assert_eq!(states.iter().filter(|state| **state == CapabilityState::Degraded).count(), 8);
    }

    #[test]
    fn missing_resources_are_noted_as_unsupported_signals() {
        let host = FakeHost::new();
        host.proc("pressure/cpu", CPU);
        let context = host.context(0);
        PressureCollector::new().collect(&context).unwrap();
        let unsupported = signals(&context)
            .into_iter()
            .filter(|(_, state)| *state == CapabilityState::Unsupported)
            .count();
        assert_eq!(unsupported, 4 + 16);
    }

    #[test]
    fn when_every_file_is_malformed_the_error_surfaces() {
        let host = FakeHost::new();
        host.proc("pressure/cpu", "garbage\n")
            .proc("pressure/memory", "garbage\n")
            .proc("pressure/io", "garbage\n");
        let error = PressureCollector::new().collect(&host.context(0)).unwrap_err();
        assert!(!error.is_unavailable());
    }

    fn pressure_files(host: &FakeHost, cpu: u64, memory_some: u64, memory_full: u64, io: u64) {
        host.proc("pressure/cpu", &format!("some avg10=0.00 avg60=0.00 avg300=0.00 total={cpu}\n"))
            .proc(
                "pressure/memory",
                &format!(
                    "some avg10=0.00 avg60=0.00 avg300=0.00 total={memory_some}\n\
                 full avg10=0.00 avg60=0.00 avg300=0.00 total={memory_full}\n"
                ),
            )
            .proc(
                "pressure/io",
                &format!(
                    "some avg10=0.00 avg60=0.00 avg300=0.00 total={io}\n\
                 full avg10=0.00 avg60=0.00 avg300=0.00 total={io}\n"
                ),
            );
    }

    #[test]
    fn the_first_round_has_no_stall_and_the_second_reports_the_share_of_the_interval() {
        let host = FakeHost::new();
        let mut collector = PressureCollector::new();
        pressure_files(&host, 1_000_000, 500_000, 100_000, 0);
        let first = collector.collect(&host.context(10)).unwrap();
        assert!(!has(&first, "pressure.some_stall_percent"));
        assert!(!has(&first, "pressure.full_stall_percent"));
        pressure_files(&host, 2_000_000, 700_000, 150_000, 40_000);
        let second = collector.collect(&host.context(12)).unwrap();
        assert_close(value_where(&second, "pressure.some_stall_percent", "resource", "cpu"), 50.0);
        assert_close(
            value_where(&second, "pressure.some_stall_percent", "resource", "memory"),
            10.0,
        );
        assert_close(
            value_where(&second, "pressure.full_stall_percent", "resource", "memory"),
            2.5,
        );
        assert_close(value_where(&second, "pressure.some_stall_percent", "resource", "io"), 2.0);
        assert_eq!(count(&second, "pressure.some_stall_percent"), 3);
        assert_eq!(count(&second, "pressure.full_stall_percent"), 2);
    }

    #[test]
    fn the_stall_is_measured_over_the_time_between_two_rounds() {
        let host = FakeHost::new();
        let mut collector = PressureCollector::new();
        pressure_files(&host, 0, 0, 0, 0);
        collector.collect(&host.context(0)).unwrap();
        pressure_files(&host, 600_000, 0, 0, 0);
        let samples = collector.collect(&host.context(3)).unwrap();
        assert_close(value_where(&samples, "pressure.some_stall_percent", "resource", "cpu"), 20.0);
    }

    #[test]
    fn a_stall_longer_than_the_interval_is_capped_at_one_hundred_percent() {
        let host = FakeHost::new();
        let mut collector = PressureCollector::new();
        pressure_files(&host, 0, 0, 0, 0);
        collector.collect(&host.context(0)).unwrap();
        pressure_files(&host, 2_100_000, 0, 0, 0);
        let samples = collector.collect(&host.context(2)).unwrap();
        assert_close(
            value_where(&samples, "pressure.some_stall_percent", "resource", "cpu"),
            100.0,
        );
    }

    #[test]
    fn a_total_that_goes_backwards_is_an_interruption_and_the_next_round_rebases() {
        let host = FakeHost::new();
        let mut collector = PressureCollector::new();
        pressure_files(&host, 5_000_000, 0, 0, 0);
        collector.collect(&host.context(0)).unwrap();
        pressure_files(&host, 1_000, 0, 0, 0);
        let context = host.context(2);
        let samples = collector.collect(&context).unwrap();
        assert!(
            !samples.iter().any(|sample| sample.metric.name() == "pressure.some_stall_percent"
                && sample.labels.get("resource") == Some("cpu"))
        );
        assert_eq!(
            interruptions(&context),
            [("pressure.some_stall_percent".to_owned(), GapReason::CounterReset)]
        );
        pressure_files(&host, 1_001_000, 0, 0, 0);
        let later = collector.collect(&host.context(4)).unwrap();
        assert_close(value_where(&later, "pressure.some_stall_percent", "resource", "cpu"), 50.0);
    }

    #[test]
    fn a_resource_that_was_unreadable_starts_again_instead_of_averaging_over_the_gap() {
        let host = FakeHost::new();
        let mut collector = PressureCollector::new();
        pressure_files(&host, 0, 0, 0, 0);
        collector.collect(&host.context(0)).unwrap();
        host.proc("pressure/cpu", "garbage\n");
        collector.collect(&host.context(2)).unwrap();
        pressure_files(&host, 8_000_000, 0, 0, 0);
        let resumed = collector.collect(&host.context(4)).unwrap();
        assert!(
            !resumed.iter().any(|sample| sample.metric.name() == "pressure.some_stall_percent"
                && sample.labels.get("resource") == Some("cpu"))
        );
        pressure_files(&host, 9_000_000, 0, 0, 0);
        let settled = collector.collect(&host.context(6)).unwrap();
        assert_close(value_where(&settled, "pressure.some_stall_percent", "resource", "cpu"), 50.0);
    }

    #[test]
    fn a_kernel_that_prints_no_total_is_noted_and_keeps_the_averages() {
        let host = FakeHost::new();
        host.proc("pressure/cpu", "some avg10=12.00 avg60=8.00 avg300=4.00\n")
            .proc(
                "pressure/memory",
                "some avg10=1.50 avg60=0.75 avg300=0.25\nfull avg10=0.50 avg60=0.20 avg300=0.10\n",
            )
            .proc(
                "pressure/io",
                "some avg10=1.50 avg60=0.75 avg300=0.25\nfull avg10=0.50 avg60=0.20 avg300=0.10\n",
            );
        let mut collector = PressureCollector::new();
        let first = host.context(0);
        let samples = collector.collect(&first).unwrap();
        assert_close(value_where(&samples, "pressure.some_avg10", "resource", "cpu"), 12.0);
        let later = host.context(2);
        let samples = collector.collect(&later).unwrap();
        assert!(!has(&samples, "pressure.some_stall_percent"));
        assert!(!has(&samples, "pressure.full_stall_percent"));
        let missing: Vec<String> = signals(&later)
            .into_iter()
            .filter(|(name, state)| {
                name.ends_with("stall_percent") && *state == CapabilityState::Unsupported
            })
            .map(|(name, _)| name)
            .collect();
        assert_eq!(missing.iter().filter(|name| *name == "pressure.some_stall_percent").count(), 3);
        assert_eq!(missing.iter().filter(|name| *name == "pressure.full_stall_percent").count(), 3);
    }

    #[test]
    fn averages_outside_zero_to_one_hundred_are_rejected() {
        let path = Path::new("/proc/pressure/io");
        for line in [
            "some avg10=100.01 avg60=0 avg300=0 total=0",
            "some avg10=-0.5 avg60=0 avg300=0 total=0",
            "some avg10=NaN avg60=0 avg300=0 total=0",
            "some avg10=inf avg60=0 avg300=0 total=0",
        ] {
            assert!(parse_pressure(path, line).is_err(), "{line}");
        }
        assert!(parse_pressure(path, "some avg10=100.00 avg60=0.00 avg300=0 total=0").is_ok());
    }
}
