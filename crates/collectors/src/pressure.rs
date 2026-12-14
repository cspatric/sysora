use std::path::Path;

use sysora_telemetry::{CapabilityState, Labels, Reason, ReasonCode, Sample};

use crate::buffer::SampleBuffer;
use crate::metric::{
    PRESSURE_FULL_AVG10, PRESSURE_FULL_AVG60, PRESSURE_FULL_AVG300, PRESSURE_SOME_AVG10,
    PRESSURE_SOME_AVG60, PRESSURE_SOME_AVG300,
};
use crate::parse::{parse_number, read_text};
use crate::{CollectContext, CollectError, Collector};

const RESOURCES: [&str; 3] = ["cpu", "memory", "io"];
const CPU: &str = "cpu";

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PressureAverages {
    pub(crate) avg10: f64,
    pub(crate) avg60: f64,
    pub(crate) avg300: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Pressure {
    pub(crate) some: Option<PressureAverages>,
    pub(crate) full: Option<PressureAverages>,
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
        *slot = Some(parse_averages(path, tokens)?);
    }
    if pressure.some.is_none() && pressure.full.is_none() {
        return Err(CollectError::parse(path, "neither a some nor a full line"));
    }
    Ok(pressure)
}

fn parse_averages<'a>(
    path: &Path,
    tokens: impl Iterator<Item = &'a str>,
) -> Result<PressureAverages, CollectError> {
    let mut avg10 = None;
    let mut avg60 = None;
    let mut avg300 = None;
    for token in tokens {
        let Some((key, value)) = token.split_once('=') else { continue };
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
        (Some(avg10), Some(avg60), Some(avg300)) => Ok(PressureAverages { avg10, avg60, avg300 }),
        _ => Err(CollectError::parse(path, "a line lacks avg10, avg60 or avg300")),
    }
}

fn note_unreadable(context: &CollectContext<'_>, labels: &Labels, error: &CollectError) {
    let (state, code) = error.capability();
    let reason = Reason::new(code, error.to_string());
    for metric in [
        &PRESSURE_SOME_AVG10,
        &PRESSURE_SOME_AVG60,
        &PRESSURE_SOME_AVG300,
        &PRESSURE_FULL_AVG10,
        &PRESSURE_FULL_AVG60,
        &PRESSURE_FULL_AVG300,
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
    for metric in [&PRESSURE_FULL_AVG10, &PRESSURE_FULL_AVG60, &PRESSURE_FULL_AVG300] {
        context.notes().signal(metric, labels, CapabilityState::Unsupported, reason.clone());
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PressureCollector;

impl PressureCollector {
    pub fn new() -> Self {
        Self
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
            let path = context.paths.proc_path(format!("pressure/{resource}"));
            let labels = Labels::single("resource", resource);
            let parsed = read_text(&path).and_then(|text| parse_pressure(&path, &text));
            let pressure = match parsed {
                Ok(pressure) => pressure,
                Err(error) => {
                    note_unreadable(context, &labels, &error);
                    first_error.get_or_insert(error);
                    continue;
                }
            };
            readable += 1;
            if let Some(some) = pressure.some {
                buffer.labeled(&PRESSURE_SOME_AVG10, &labels, some.avg10);
                buffer.labeled(&PRESSURE_SOME_AVG60, &labels, some.avg60);
                buffer.labeled(&PRESSURE_SOME_AVG300, &labels, some.avg300);
            }
            if resource == CPU {
                note_undefined_full(context, &labels);
            } else if let Some(full) = pressure.full {
                buffer.labeled(&PRESSURE_FULL_AVG10, &labels, full.avg10);
                buffer.labeled(&PRESSURE_FULL_AVG60, &labels, full.avg60);
                buffer.labeled(&PRESSURE_FULL_AVG300, &labels, full.avg300);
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

    use sysora_telemetry::CapabilityState;

    use super::{PressureCollector, parse_pressure};
    use crate::Collector;
    use crate::testing::{FakeHost, assert_close, count, has, signals, value_where};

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
        assert_eq!(states.iter().filter(|state| **state == CapabilityState::Degraded).count(), 6);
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
        assert_eq!(unsupported, 3 + 12);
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
