use std::io::{self, Write};
use std::thread;

use serde::Serialize;
use sysora_agent::Config;
use sysora_collectors::{CollectContext, CollectionReport, CollectorSet};
use sysora_host::HostPaths;
use sysora_telemetry::{Labels, MetricKind, Sample, Timestamp, Unit};

use crate::args::{Format, SnapshotArgs};
use crate::{CliError, Outcome, render};

#[derive(Serialize)]
struct Line<'a> {
    metric: &'a str,
    unit: Unit,
    kind: MetricKind,
    labels: &'a Labels,
    value: f64,
    at: Timestamp,
}

pub(crate) fn execute(
    config: &Config,
    args: &SnapshotArgs,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let mut collectors = config.collectors.build();
    collect(&mut collectors, &config.paths, Timestamp::now());
    thread::sleep(args.wait);
    let report = collect(&mut collectors, &config.paths, Timestamp::now());
    for failure in report.failures.iter().filter(|failure| !failure.unavailable) {
        writeln!(err, "collector {} failed: {}", failure.collector, failure.message)?;
    }
    let samples = select(report.samples, args.prefix.as_deref());
    write_samples(out, args.format, &samples)?;
    Ok(Outcome::Success)
}

pub(crate) fn collect(
    collectors: &mut CollectorSet,
    paths: &HostPaths,
    at: Timestamp,
) -> CollectionReport {
    collectors.collect(&CollectContext { paths, at })
}

pub(crate) fn select(mut samples: Vec<Sample>, prefix: Option<&str>) -> Vec<Sample> {
    if let Some(prefix) = prefix {
        samples.retain(|sample| sample.metric.name().starts_with(prefix));
    }
    samples.sort_by(|left, right| {
        left.metric.name().cmp(right.metric.name()).then_with(|| left.labels.cmp(&right.labels))
    });
    samples
}

pub(crate) fn write_samples(
    out: &mut dyn Write,
    format: Format,
    samples: &[Sample],
) -> Result<(), CliError> {
    match format {
        Format::Text => write_text(out, samples)?,
        Format::Json => write_json(out, samples)?,
    }
    Ok(())
}

fn write_text(out: &mut dyn Write, samples: &[Sample]) -> io::Result<()> {
    let rows: Vec<(String, String)> =
        samples.iter().map(|sample| (sample.key().to_string(), value_of(sample))).collect();
    let width = rows.iter().map(|(name, _)| name.chars().count()).max().unwrap_or(0);
    for (name, value) in rows {
        writeln!(out, "{name:<width$}  {value}")?;
    }
    Ok(())
}

fn write_json(out: &mut dyn Write, samples: &[Sample]) -> Result<(), CliError> {
    for sample in samples {
        let line = Line {
            metric: sample.metric.name(),
            unit: sample.metric.unit(),
            kind: sample.metric.kind(),
            labels: &sample.labels,
            value: sample.value,
            at: sample.at,
        };
        serde_json::to_writer(&mut *out, &line)?;
        writeln!(out)?;
    }
    Ok(())
}

fn value_of(sample: &Sample) -> String {
    let value = sample.value;
    match sample.metric.unit() {
        Unit::Bytes => render::bytes(value),
        Unit::BytesPerSecond => format!("{}/s", render::bytes(value)),
        Unit::Percent => format!("{} %", render::number(value)),
        Unit::CountPerSecond => format!("{} /s", render::number(value)),
        Unit::Seconds => format!("{} s", render::number(value)),
        Unit::Microseconds => format!("{} us", render::number(value)),
        Unit::Cores => format!("{} cores", render::number(value)),
        Unit::Count | Unit::Ratio => render::number(value),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use sysora_agent::Config;
    use sysora_host::HostPaths;
    use sysora_telemetry::{Labels, Metric, Sample, Timestamp, Unit};

    use super::{collect, select, write_samples};
    use crate::args::Format;

    fn sample(metric: &Metric, value: f64) -> Sample {
        Sample::new(metric, value, Timestamp::from_unix_millis(5_000))
    }

    fn fixture() -> Vec<Sample> {
        let used = Metric::gauge("mem.used_percent", Unit::Percent);
        let total = Metric::gauge("mem.total_bytes", Unit::Bytes);
        let fs_used = Metric::gauge("fs.used_percent", Unit::Percent);
        vec![
            sample(&used, 41.25),
            sample(&total, 17_179_869_184.0),
            sample(&fs_used, 63.0).labeled(Labels::single("mount", "/")),
            sample(&fs_used, 12.0).labeled(Labels::single("mount", "/data")),
        ]
    }

    #[test]
    fn selection_sorts_by_name_then_labels() {
        let names: Vec<String> =
            select(fixture(), None).iter().map(|sample| sample.key().to_string()).collect();
        assert_eq!(
            names,
            [
                r#"fs.used_percent{mount="/"}"#,
                r#"fs.used_percent{mount="/data"}"#,
                "mem.total_bytes",
                "mem.used_percent",
            ]
        );
    }

    #[test]
    fn selection_keeps_only_the_requested_prefix() {
        let names: Vec<String> = select(fixture(), Some("mem."))
            .iter()
            .map(|sample| sample.metric.name().to_owned())
            .collect();
        assert_eq!(names, ["mem.total_bytes", "mem.used_percent"]);
        assert_eq!(select(fixture(), Some("nothing.")), Vec::new());
    }

    #[test]
    fn text_output_aligns_values_and_formats_units() {
        let mut out = Vec::new();
        write_samples(&mut out, Format::Text, &select(fixture(), Some("mem."))).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "mem.total_bytes   16.0 GiB\nmem.used_percent  41.25 %\n"
        );
    }

    #[test]
    fn json_output_is_one_object_per_sample() {
        let mut out = Vec::new();
        write_samples(&mut out, Format::Json, &select(fixture(), Some("fs."))).unwrap();
        let text = String::from_utf8(out).unwrap();
        let lines: Vec<serde_json::Value> =
            text.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["metric"], "fs.used_percent");
        assert_eq!(lines[0]["unit"], "percent");
        assert_eq!(lines[0]["kind"], "gauge");
        assert_eq!(lines[0]["labels"]["mount"], "/");
        assert_eq!(lines[0]["value"], 63.0);
        assert_eq!(lines[0]["at"], 5_000);
    }

    #[test]
    fn collecting_a_fake_host_yields_its_memory_metrics() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("proc")).unwrap();
        fs::write(
            dir.path().join("proc/meminfo"),
            "MemTotal: 1000 kB\nMemAvailable: 250 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n",
        )
        .unwrap();
        let config = Config::default();
        let mut collectors = config.collectors.build();
        let paths = HostPaths::under(dir.path());
        let report = collect(&mut collectors, &paths, Timestamp::from_unix_millis(1_000));
        let used = report
            .samples
            .iter()
            .find(|sample| sample.metric.name() == "mem.used_percent")
            .map(|sample| sample.value);
        assert_eq!(used, Some(75.0));
    }
}
