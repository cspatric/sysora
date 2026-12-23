use std::io::{self, Write};

use sysora_agent::{
    CollectorState, Config, Liveness, ModelsStatus, StateFileStatus, StatusFile, StatusReport,
};
use sysora_telemetry::{CapabilityState, Timestamp, count_as_f64, lossy_f64};

use super::governance;
use crate::args::{Format, FormatArgs};
use crate::render::{self, Table};
use crate::{CliError, Outcome};

pub(crate) fn execute(
    config: &Config,
    args: &FormatArgs,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let report = StatusFile::new(&config.status.path).read()?;
    match args.format {
        Format::Json => {
            serde_json::to_writer_pretty(&mut *out, &report)?;
            writeln!(out)?;
        }
        Format::Text => write_text(out, &report, Timestamp::now())?,
    }
    Ok(Outcome::Success)
}

pub(super) fn state_word(state: CollectorState) -> &'static str {
    match state {
        CollectorState::Healthy => "healthy",
        CollectorState::Degraded => "degraded",
        CollectorState::Unavailable => "unavailable",
    }
}

pub(super) fn models_line(models: &ModelsStatus) -> String {
    match models {
        ModelsStatus::Disabled => "disabled".to_owned(),
        ModelsStatus::Missing { dir } => format!("no pack at {}", dir.display()),
        ModelsStatus::Invalid { dir, error } => {
            format!("invalid pack at {}: {error}", dir.display())
        }
        ModelsStatus::Loaded(summary) => format!(
            "{} loaded, {} rejected, {} of {} in use",
            summary.loaded.len(),
            summary.rejected.len(),
            render::bytes(count_as_f64(summary.used_bytes)),
            render::bytes(count_as_f64(summary.budget_bytes))
        ),
    }
}

fn liveness_line(report: &StatusReport, now: Timestamp) -> String {
    let age = render::duration(now.duration_since(report.updated_at));
    match report.liveness(now) {
        Liveness::Alive => format!("running, updated {age} ago"),
        Liveness::Stale => format!("stale, last updated {age} ago"),
        Liveness::Stopped => format!("stopped, last updated {age} ago"),
    }
}

fn write_text(out: &mut dyn Write, report: &StatusReport, now: Timestamp) -> io::Result<()> {
    writeln!(out, "sysora {}, {}", report.version, liveness_line(report, now))?;
    write!(out, "rounds       {} every {}", report.ticks, render::duration(report.interval))?;
    match &report.last_tick {
        Some(tick) => writeln!(
            out,
            " (last: {} samples, {}, {} findings)",
            tick.samples,
            render::micros(tick.duration),
            tick.findings
        )?,
        None => writeln!(out)?,
    }
    writeln!(out, "environment  {}", report.environment.summary())?;
    writeln!(out, "models       {}", models_line(&report.models))?;
    if let ModelsStatus::Loaded(summary) = &report.models {
        for rejected in &summary.rejected {
            writeln!(out, "             rejected {}: {}", rejected.id, rejected.reason)?;
        }
    }
    if let Some(calibration) = &report.calibration {
        writeln!(out, "calibration  {}", calibration.summary())?;
        for output in &calibration.outputs {
            writeln!(out, "             {}", output.describe())?;
        }
        if let StateFileStatus::Ignored { reason } = &calibration.file {
            writeln!(out, "             saved state ignored: {reason}")?;
        }
        if let Some(error) = &calibration.last_error {
            writeln!(out, "             saving the learned state failed: {error}")?;
        }
    }
    governance::write_summary(out, report, now)?;
    governance::write_reload(out, report)?;
    governance::write_history(out, report)?;
    let sinks: Vec<String> = report
        .sinks
        .iter()
        .map(|sink| format!("{} {}", sink.name, if sink.failing { "failing" } else { "ok" }))
        .collect();
    writeln!(
        out,
        "sinks        {}",
        if sinks.is_empty() { "none".to_owned() } else { sinks.join(", ") }
    )?;
    if let Some(recorder) = &report.recorder {
        let state = match (recorder.failing, recorder.errors) {
            (true, errors) => format!(", failing, {errors} errors"),
            (false, 0) => String::new(),
            (false, errors) => format!(", {errors} errors"),
        };
        writeln!(
            out,
            "recorder     {} rounds, {} written to {}{state}",
            recorder.rounds,
            render::bytes(lossy_f64(recorder.bytes)),
            recorder.path.display()
        )?;
    }
    writeln!(
        out,
        "store        {} series, {} samples rejected",
        report.store.series,
        report.store.rejected_by_series_limit
            + report.store.rejected_not_finite
            + report.store.rejected_out_of_order
    )?;
    write_collectors(out, report)?;
    governance::write_schedule(out, report)?;
    write_capabilities(out, report, now)?;
    governance::write_flow(out, report)?;
    governance::write_stages(out, report)?;
    governance::write_caps(out, report)?;
    write_observers(out, report)?;
    write_incidents(out, report, now)
}

fn write_collectors(out: &mut dyn Write, report: &StatusReport) -> io::Result<()> {
    writeln!(out, "\ncollectors")?;
    let mut table = Table::new(&["NAME", "STATE", "RUNS", "FAILURES", "SAMPLES", "LAST", "ERROR"]);
    for collector in &report.collectors {
        table.row(vec![
            collector.name.clone(),
            state_word(collector.state).to_owned(),
            collector.runs.to_string(),
            collector.failures.to_string(),
            collector.last_samples.to_string(),
            render::micros(collector.last_duration),
            collector.last_error.clone().unwrap_or_default(),
        ]);
    }
    table.write(out, 2)
}

pub(super) fn write_capabilities(
    out: &mut dyn Write,
    report: &StatusReport,
    now: Timestamp,
) -> io::Result<()> {
    writeln!(out, "\ncapabilities")?;
    let mut table = Table::new(&["SOURCE", "SIGNAL", "STATE", "FOR", "REASON"]);
    for capability in report
        .capabilities
        .iter()
        .filter(|capability| capability.state != CapabilityState::Available)
    {
        table.row(vec![
            capability.source.clone(),
            capability.signal.clone().unwrap_or_else(|| "-".to_owned()),
            capability.state.to_string(),
            render::duration(now.duration_since(capability.since)),
            capability.reason.as_ref().map(ToString::to_string).unwrap_or_default(),
        ]);
    }
    if table.is_empty() {
        return writeln!(out, "  every source is available");
    }
    table.write(out, 2)
}

pub(super) fn write_observers(out: &mut dyn Write, report: &StatusReport) -> io::Result<()> {
    writeln!(out, "\nobservers")?;
    let mut table = Table::new(&[
        "NAME",
        "RUNS",
        "FINDINGS",
        "FAULTS",
        "EVALUATED",
        "INSUFFICIENT",
        "UNAVAILABLE",
        "LAST",
        "STATE",
    ]);
    for observer in &report.observers {
        table.row(vec![
            observer.name.clone(),
            observer.runs.to_string(),
            observer.findings.to_string(),
            observer.faults.to_string(),
            observer.evaluated.to_string(),
            observer.insufficient.to_string(),
            observer.unavailable.to_string(),
            format!("{} us", observer.last_duration_micros),
            if observer.disabled { "disabled".to_owned() } else { "active".to_owned() },
        ]);
    }
    table.write(out, 2)
}

pub(super) fn write_incidents(
    out: &mut dyn Write,
    report: &StatusReport,
    now: Timestamp,
) -> io::Result<()> {
    writeln!(out, "\nopen incidents")?;
    if report.incidents.is_empty() {
        return writeln!(out, "  none");
    }
    let mut table = Table::new(&["ID", "DOMAIN", "SEVERITY", "PEAK", "OPEN FOR", "ACTIVE"]);
    for incident in &report.incidents {
        table.row(vec![
            incident.id.clone(),
            incident.domain.as_str().to_owned(),
            incident.severity.as_str().to_owned(),
            incident.peak_severity.as_str().to_owned(),
            render::duration(now.duration_since(incident.opened_at)),
            incident.active_count().to_string(),
        ]);
    }
    table.write(out, 2)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sysora_agent::{
        Agent, CollectorReport, CollectorState, Config, ModelsConfig, StatusConfig, StatusReport,
        StoreReport,
    };
    use sysora_host::HostPaths;
    use sysora_telemetry::{CapabilityReport, CapabilityState, Reason, ReasonCode, Timestamp};

    use super::{execute, write_text};
    use crate::Outcome;
    use crate::args::{Format, FormatArgs};

    fn run_agent(dir: &std::path::Path, memory_used_percent: u64) -> (Config, Timestamp) {
        std::fs::create_dir_all(dir.join("proc")).unwrap();
        let available = 1_000_000 - 1_000_000 * memory_used_percent / 100;
        std::fs::write(
            dir.join("proc/meminfo"),
            format!("MemTotal: 1000000 kB\nMemAvailable: {available} kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n"),
        )
        .unwrap();
        let config = Config {
            paths: HostPaths::under(dir),
            sinks: Vec::new(),
            status: StatusConfig { enabled: true, path: dir.join("status.json") },
            models: ModelsConfig { enabled: false, ..ModelsConfig::default() },
            ..Config::default()
        };
        let mut agent = Agent::new(config.clone()).unwrap();
        let at = Timestamp::from_unix_millis(1_700_000_000_000);
        for round in 0..5 {
            agent.tick(at.saturating_add(Duration::from_secs(round * 10)));
        }
        (config, at.saturating_add(Duration::from_secs(45)))
    }

    fn report_of(config: &Config) -> StatusReport {
        sysora_agent::StatusFile::new(&config.status.path).read().unwrap()
    }

    #[test]
    fn the_text_report_summarises_the_whole_agent() {
        let dir = tempfile::tempdir().unwrap();
        let (config, now) = run_agent(dir.path(), 95);
        let mut out = Vec::new();
        write_text(&mut out, &report_of(&config), now).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("sysora "), "{text}");
        assert!(text.contains("running, updated 5s ago"), "{text}");
        assert!(text.contains("rounds       5 every 10s"), "{text}");
        assert!(text.contains("models       disabled"), "{text}");
        assert!(text.contains("collectors\n"), "{text}");
        assert!(text.contains("memory"), "{text}");
        assert!(text.contains("healthy"), "{text}");
        assert!(text.contains("observers\n"), "{text}");
        assert!(text.contains("threshold"), "{text}");
        assert!(text.contains("open incidents\n"), "{text}");
        assert!(text.contains("memory-"), "{text}");
    }

    #[test]
    fn the_text_report_shows_calibration_only_when_the_host_calibrates() {
        let dir = tempfile::tempdir().unwrap();
        let (config, now) = run_agent(dir.path(), 30);
        let mut report = report_of(&config);
        let mut out = Vec::new();
        write_text(&mut out, &report, now).unwrap();
        assert!(!String::from_utf8(out).unwrap().contains("calibration"));
        report.calibration = Some(sysora_agent::CalibrationStatus {
            mode: sysora_agent::CalibrationMode::Host,
            file: sysora_agent::StateFileStatus::Ignored { reason: "it is damaged".to_owned() },
            ignored_entries: 1,
            saves: 0,
            last_error: Some("permission denied".to_owned()),
            outputs: vec![sysora_observers::CalibrationReport {
                model: "nano-memory".to_owned(),
                output: String::new(),
                state: sysora_observers::CalibrationState::Warming,
                progress: 0.31,
                warmup_seconds: 86_400,
                elapsed_seconds: 26_784,
                observations: 2_678,
                host_quantile: 0.99,
                margin: 1.0,
                pack_warning: Some(0.6),
                pack_critical: Some(0.9),
                learned: None,
                host_limit: None,
                effective_warning: None,
                effective_critical: None,
                can_alert: true,
                held_back: 4,
            }],
        });
        let mut out = Vec::new();
        write_text(&mut out, &report, now).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains("calibration  host, 0 learned, 1 warming, the slowest at 31%, findings held back, 1 saved entries ignored"),
            "{text}"
        );
        assert!(text.contains("nano-memory warming 31%"), "{text}");
        assert!(text.contains("saved state ignored: it is damaged"), "{text}");
        assert!(text.contains("saving the learned state failed: permission denied"), "{text}");
    }

    #[test]
    fn the_text_report_shows_the_governor_the_schedule_the_stages_and_the_caps() {
        let dir = tempfile::tempdir().unwrap();
        let (config, now) = run_agent(dir.path(), 30);
        let mut out = Vec::new();
        write_text(&mut out, &report_of(&config), now).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("governor     normal"), "{text}");
        assert!(text.contains("\nschedule\n"), "{text}");
        assert!(text.contains("memory      C0     1      10s     runs"), "{text}");
        assert!(text.contains("\nstages\n"), "{text}");
        assert!(text.contains("collect"), "{text}");
        assert!(text.contains("\ncaps\n"), "{text}");
        assert!(text.contains("store.max_series"), "{text}");
    }

    #[test]
    fn an_available_host_says_so_and_an_impaired_source_is_listed_with_its_reason() {
        let dir = tempfile::tempdir().unwrap();
        let (config, now) = run_agent(dir.path(), 30);
        let mut report = report_of(&config);
        report.capabilities.retain(|capability| capability.state == CapabilityState::Available);
        let mut out = Vec::new();
        write_text(&mut out, &report, now).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("capabilities\n  every source is available\n"), "{text}");
        report.capabilities.push(CapabilityReport {
            source: "pressure".to_owned(),
            signal: Some("pressure.full_avg10{resource=\"cpu\"}".to_owned()),
            state: CapabilityState::Unsupported,
            reason: Some(Reason::new(ReasonCode::UndefinedByKernel, "cpu full is undefined")),
            since: report.updated_at,
        });
        let mut out = Vec::new();
        write_text(&mut out, &report, now).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(!text.contains("every source is available"), "{text}");
        assert!(text.contains("pressure.full_avg10"), "{text}");
        assert!(text.contains("unsupported"), "{text}");
        assert!(text.contains("undefined_by_kernel: cpu full is undefined"), "{text}");
    }

    #[test]
    fn a_calm_host_has_no_open_incidents() {
        let dir = tempfile::tempdir().unwrap();
        let (config, now) = run_agent(dir.path(), 30);
        let mut out = Vec::new();
        write_text(&mut out, &report_of(&config), now).unwrap();
        assert!(String::from_utf8(out).unwrap().ends_with("open incidents\n  none\n"));
    }

    #[test]
    fn json_output_is_the_status_report_itself() {
        let dir = tempfile::tempdir().unwrap();
        let (config, _) = run_agent(dir.path(), 30);
        let mut out = Vec::new();
        let outcome = execute(&config, &FormatArgs { format: Format::Json }, &mut out).unwrap();
        assert_eq!(outcome, Outcome::Success);
        let parsed: StatusReport = serde_json::from_slice(&out).unwrap();
        assert_eq!(parsed, report_of(&config));
        assert_eq!(parsed.ticks, 5);
    }

    #[test]
    fn a_missing_status_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            status: StatusConfig { enabled: true, path: dir.path().join("none.json") },
            ..Config::default()
        };
        let mut out = Vec::new();
        assert!(execute(&config, &FormatArgs { format: Format::Text }, &mut out).is_err());
    }

    #[test]
    fn failing_collectors_and_stale_reports_are_visible() {
        let dir = tempfile::tempdir().unwrap();
        let (config, _) = run_agent(dir.path(), 30);
        let mut report = report_of(&config);
        report.collectors.push(CollectorReport {
            name: "cgroup".to_owned(),
            state: CollectorState::Degraded,
            capability: Some(CapabilityState::Degraded),
            reason: None,
            runs: 3,
            failures: 3,
            consecutive_failures: 3,
            last_error: Some("cannot parse memory.max".to_owned()),
            last_duration: Duration::from_micros(80),
            last_samples: 0,
        });
        report.store =
            StoreReport { series: 10, rejected_by_series_limit: 2, ..StoreReport::default() };
        let later = report.updated_at.saturating_add(Duration::from_secs(300));
        let mut out = Vec::new();
        write_text(&mut out, &report, later).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("stale, last updated 5m ago"), "{text}");
        assert!(text.contains("degraded"), "{text}");
        assert!(text.contains("cannot parse memory.max"), "{text}");
        assert!(text.contains("10 series, 2 samples rejected"), "{text}");
    }
}
