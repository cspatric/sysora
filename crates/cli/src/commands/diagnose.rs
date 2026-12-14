use std::collections::BTreeMap;
use std::io::{self, Write};
use std::time::{Duration, Instant};

use serde::Serialize;
use sysora_agent::{Agent, CollectorState, Config, MemorySink, Record, Shutdown, StatusReport};
use sysora_event_engine::SeriesStore;
use sysora_observers::{Finding, Phase};
use sysora_telemetry::{CapabilityState, ReasonCode, Timestamp};

use super::status::{models_line, state_word, write_incidents, write_observers};
use crate::args::{DiagnoseArgs, Format};
use crate::render::{self, Table};
use crate::{CliError, Outcome};

const HOTSPOT_COUNT: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Quantity {
    Bytes,
    Cores,
    Percent,
}

#[derive(Debug, Serialize)]
struct Ranked {
    subject: String,
    value: f64,
    quantity: Quantity,
}

#[derive(Debug, Default, Serialize)]
struct Hotspots {
    memory_by_cgroup: Vec<Ranked>,
    cpu_by_cgroup: Vec<Ranked>,
    filesystems: Vec<Ranked>,
    disks: Vec<Ranked>,
    pressure: Vec<Ranked>,
}

#[derive(Debug, Serialize)]
struct Run {
    requested_rounds: u32,
    completed_rounds: u32,
    #[serde(with = "sysora_telemetry::duration::text")]
    interval: Duration,
    elapsed_millis: u64,
    interrupted: bool,
}

#[derive(Debug, Serialize)]
struct Report {
    run: Run,
    status: StatusReport,
    findings: Vec<Finding>,
    hotspots: Hotspots,
    limits: Vec<String>,
}

pub(crate) fn execute(
    config: &Config,
    args: &DiagnoseArgs,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let shutdown = Shutdown::listen()?;
    let started = Instant::now();
    let interval = args.interval;
    let pace = |round: u32| {
        if round > 0 {
            let due = started + interval.saturating_mul(round);
            if shutdown.wait(due.saturating_duration_since(Instant::now())) {
                return None;
            }
        }
        Some(Timestamp::now())
    };
    let report = diagnose(config, args.rounds, interval, pace)?;
    match args.format {
        Format::Json => {
            serde_json::to_writer_pretty(&mut *out, &report)?;
            writeln!(out)?;
        }
        Format::Text => write_text(out, &report)?,
    }
    Ok(if report.run.interrupted { Outcome::Interrupted } else { Outcome::Success })
}

fn bounded(config: &Config, interval: Duration) -> Config {
    let mut config = config.clone();
    config.agent.interval = interval;
    config.store.stale_after = config.store.stale_after.max(interval.saturating_mul(3));
    config.sinks.clear();
    config.status.enabled = false;
    config.recorder.enabled = false;
    config
}

fn diagnose(
    config: &Config,
    rounds: u32,
    interval: Duration,
    mut pace: impl FnMut(u32) -> Option<Timestamp>,
) -> Result<Report, CliError> {
    let sink = MemorySink::new();
    let mut agent = Agent::builder(bounded(config, interval)).sink(sink.clone()).build()?;
    let mut first = None;
    let mut last = None;
    let mut completed = 0;
    while completed < rounds {
        let Some(at) = pace(completed) else {
            break;
        };
        agent.tick(at);
        first.get_or_insert(at);
        last = Some(at);
        completed += 1;
    }
    let now = last.unwrap_or_else(Timestamp::now);
    let elapsed = match first {
        Some(first) => now.duration_since(first),
        None => Duration::ZERO,
    };
    let run = Run {
        requested_rounds: rounds,
        completed_rounds: completed,
        interval,
        elapsed_millis: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
        interrupted: completed < rounds,
    };
    let status = agent.status(now);
    let limits = limits(&run);
    Ok(Report {
        findings: active(&sink.records()),
        hotspots: hotspots(agent.store(), now, interval),
        run,
        status,
        limits,
    })
}

fn active(records: &[Record]) -> Vec<Finding> {
    let mut open: BTreeMap<String, Finding> = BTreeMap::new();
    for record in records {
        let Record::Finding { finding, .. } = record else {
            continue;
        };
        match finding.phase {
            Phase::Raised | Phase::Updated => {
                open.insert(finding.id(), finding.clone());
            }
            Phase::Cleared => {
                open.remove(&finding.id());
            }
        }
    }
    let mut findings: Vec<Finding> = open.into_values().collect();
    findings.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| a.id().cmp(&b.id())));
    findings
}

fn hotspots(store: &SeriesStore, at: Timestamp, interval: Duration) -> Hotspots {
    let rank = |metric: &str, label: &str, quantity: Quantity| {
        let mut rows: Vec<Ranked> = store
            .by_name(metric)
            .filter_map(|(key, series)| {
                let point =
                    series.latest().filter(|point| at.duration_since(point.at) < interval)?;
                let subject = key.labels().get(label)?;
                point.value.is_finite().then(|| Ranked {
                    subject: subject.to_owned(),
                    value: point.value,
                    quantity,
                })
            })
            .collect();
        rows.sort_by(|a, b| b.value.total_cmp(&a.value).then_with(|| a.subject.cmp(&b.subject)));
        rows.truncate(HOTSPOT_COUNT);
        rows
    };
    Hotspots {
        memory_by_cgroup: rank("cgroup.memory_working_set_bytes", "cgroup", Quantity::Bytes),
        cpu_by_cgroup: rank("cgroup.cpu_usage_cores", "cgroup", Quantity::Cores),
        filesystems: rank("fs.used_percent", "mount", Quantity::Percent),
        disks: rank("disk.busy_percent", "device", Quantity::Percent),
        pressure: rank("pressure.some_avg10", "resource", Quantity::Percent),
    }
}

fn limits(run: &Run) -> Vec<String> {
    let mut limits = vec![
        format!(
            "This is a bounded run of {} rounds. Detectors that need a longer history report as insufficient, so a quiet report does not show that the host is healthy.",
            run.completed_rounds
        ),
        "It lists what the observers saw and where load sits. It is not a root-cause analysis: no model reasons over the findings yet.".to_owned(),
    ];
    if run.interrupted {
        limits.push(format!(
            "The run was interrupted after {} of {} rounds.",
            run.completed_rounds, run.requested_rounds
        ));
    }
    if run.completed_rounds < 2 {
        limits
            .push("Rates need two rounds, so CPU, disk and network rates are missing.".to_owned());
    }
    limits
}

fn nearest_second(elapsed: Duration) -> Duration {
    if elapsed.as_secs() == 0 {
        return elapsed;
    }
    let seconds = u64::try_from(elapsed.as_millis().saturating_add(500) / 1_000);
    Duration::from_secs(seconds.unwrap_or(u64::MAX))
}

fn write_text(out: &mut dyn Write, report: &Report) -> io::Result<()> {
    let run = &report.run;
    let status = &report.status;
    let now = status.updated_at;
    let rounds = if run.interrupted {
        format!("interrupted after {} of {} rounds", run.completed_rounds, run.requested_rounds)
    } else {
        format!("{} rounds", run.completed_rounds)
    };
    writeln!(
        out,
        "sysora diagnose: {rounds}, {} apart, {} in all",
        render::duration(run.interval),
        render::duration(nearest_second(Duration::from_millis(run.elapsed_millis)))
    )?;
    writeln!(out, "environment  {}", status.environment.summary())?;
    write_collector_summary(out, status)?;
    writeln!(out, "models       {}", models_line(&status.models))?;
    write_findings(out, &report.findings)?;
    write_incidents(out, status, now)?;
    write_hotspots(out, &report.hotspots)?;
    write_not_assessed(out, status)?;
    write_observers(out, status)?;
    writeln!(out, "\nlimits")?;
    for limit in &report.limits {
        writeln!(out, "  {limit}")?;
    }
    Ok(())
}

fn write_collector_summary(out: &mut dyn Write, status: &StatusReport) -> io::Result<()> {
    let count = |wanted: CollectorState| {
        status.collectors.iter().filter(|collector| collector.state == wanted).count()
    };
    writeln!(
        out,
        "collectors   {} healthy, {} degraded, {} unavailable",
        count(CollectorState::Healthy),
        count(CollectorState::Degraded),
        count(CollectorState::Unavailable)
    )?;
    for collector in status.collectors.iter().filter(|c| c.state != CollectorState::Healthy) {
        let why = collector.last_error.clone().unwrap_or_default();
        writeln!(out, "  {:<12} {:<11} {why}", collector.name, state_word(collector.state))?;
    }
    Ok(())
}

fn write_findings(out: &mut dyn Write, findings: &[Finding]) -> io::Result<()> {
    writeln!(out, "\nfindings active at the end ({})", findings.len())?;
    if findings.is_empty() {
        return writeln!(out, "  none");
    }
    let mut table = Table::new(&["SEVERITY", "DOMAIN", "RULE", "SUMMARY", "EVIDENCE"]);
    for finding in findings {
        let evidence: Vec<String> = finding
            .evidence
            .iter()
            .map(|(name, value)| format!("{name}={}", render::number(*value)))
            .collect();
        table.row(vec![
            finding.severity.to_string(),
            finding.domain.to_string(),
            finding.rule.clone(),
            finding.summary.clone(),
            evidence.join(", "),
        ]);
    }
    table.write(out, 2)
}

struct Unassessed {
    signals: usize,
    example: String,
}

fn write_not_assessed(out: &mut dyn Write, status: &StatusReport) -> io::Result<()> {
    writeln!(out, "\nnot assessed")?;
    let mut groups: BTreeMap<(String, CapabilityState, Option<ReasonCode>), Unassessed> =
        BTreeMap::new();
    for capability in status
        .capabilities
        .iter()
        .filter(|capability| capability.state != CapabilityState::Available)
    {
        let key = (
            capability.source.clone(),
            capability.state,
            capability.reason.as_ref().map(|reason| reason.code),
        );
        groups
            .entry(key)
            .or_insert_with(|| Unassessed {
                signals: 0,
                example: capability.reason.as_ref().map(ToString::to_string).unwrap_or_default(),
            })
            .signals += 1;
    }
    if groups.is_empty() {
        return writeln!(out, "  every source is available");
    }
    let mut table = Table::new(&["SOURCE", "STATE", "SIGNALS", "REASON"]);
    for ((source, state, _), group) in groups {
        table.row(vec![source, state.to_string(), group.signals.to_string(), group.example]);
    }
    table.write(out, 2)
}

fn write_hotspots(out: &mut dyn Write, hotspots: &Hotspots) -> io::Result<()> {
    writeln!(out, "\nwhere the load is, as of the last round")?;
    for (title, rows) in [
        ("memory by cgroup (working set)", &hotspots.memory_by_cgroup),
        ("cpu by cgroup", &hotspots.cpu_by_cgroup),
        ("filesystems by use", &hotspots.filesystems),
        ("disks by busy time", &hotspots.disks),
        ("pressure (some, avg10)", &hotspots.pressure),
    ] {
        writeln!(out, "  {title}")?;
        if rows.is_empty() {
            writeln!(out, "    none measured")?;
        }
        for row in rows {
            writeln!(out, "    {:>10}  {}", value_text(row), row.subject)?;
        }
    }
    Ok(())
}

fn value_text(row: &Ranked) -> String {
    match row.quantity {
        Quantity::Bytes => render::bytes(row.value),
        Quantity::Cores => format!("{} cores", render::number(row.value)),
        Quantity::Percent => format!("{}%", render::number(row.value)),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::Value;
    use sysora_agent::Config;
    use sysora_event_engine::{SeriesStore, StoreLimits};
    use sysora_telemetry::{
        CapabilityReport, CapabilityState, Labels, Metric, Reason, ReasonCode, Sample, Unit,
    };

    use super::{Quantity, Report, bounded, diagnose, hotspots, write_text};
    use crate::testing::{Host, at};

    const INTERVAL: Duration = Duration::from_secs(10);

    fn run(host: &Host, rounds: u32) -> Report {
        diagnose(&host.agent_config(), rounds, INTERVAL, |round| Some(at(u64::from(round))))
            .unwrap()
    }

    fn text(report: &Report) -> String {
        let mut out = Vec::new();
        write_text(&mut out, report).unwrap();
        String::from_utf8(out).unwrap()
    }

    fn sample(name: &str, unit: Unit, value: f64, seconds: u64, label: (&str, &str)) -> Sample {
        let moment = at(0).saturating_add(Duration::from_secs(seconds));
        Sample::new(&Metric::owned_gauge(name, unit), value, moment)
            .labeled(Labels::single(label.0.to_owned(), label.1.to_owned()))
    }

    #[test]
    fn the_time_of_a_run_is_rounded_to_the_nearest_second_and_not_cut() {
        let host = Host::new();
        let mut report = run(&host, 2);
        for (millis, expected) in [
            (400, "400ms"),
            (999, "999ms"),
            (1_499, "1s"),
            (1_500, "2s"),
            (4_999, "5s"),
            (5_001, "5s"),
        ] {
            report.run.elapsed_millis = millis;
            let shown = text(&report);
            let header = shown.lines().next().unwrap();
            assert!(header.ends_with(&format!(", {expected} in all")), "{millis}: {header}");
        }
    }

    #[test]
    fn a_host_under_memory_pressure_reports_the_active_finding_and_the_open_incident() {
        let host = Host::new();
        host.set_memory_used(95);
        let report = run(&host, 6);
        assert_eq!((report.run.completed_rounds, report.run.interrupted), (6, false));
        assert_eq!(report.run.elapsed_millis, 50_000);
        let rules: Vec<&str> =
            report.findings.iter().map(|finding| finding.rule.as_str()).collect();
        assert!(rules.contains(&"memory.high_usage"), "{rules:?}");
        assert_eq!(report.status.incidents.len(), 1);

        let shown = text(&report);
        assert!(shown.starts_with("sysora diagnose: 6 rounds, 10s apart, 50s in all\n"), "{shown}");
        for expected in [
            "\nfindings active at the end (",
            "memory.high_usage",
            "value=95",
            "\nopen incidents\n",
            "\nwhere the load is, as of the last round\n",
            "\nnot assessed\n",
            "\nobservers\n",
            "\nlimits\n",
            "not a root-cause analysis",
        ] {
            assert!(shown.contains(expected), "missing {expected:?} in\n{shown}");
        }
    }

    #[test]
    fn a_calm_host_has_no_findings_and_says_so() {
        let host = Host::new();
        host.set_memory_used(40);
        let report = run(&host, 6);
        assert_eq!(report.findings.len(), 0);
        assert!(text(&report).contains("findings active at the end (0)\n  none\n"));
    }

    #[test]
    fn a_finding_that_cleared_during_the_run_is_not_reported_as_active() {
        let host = Host::new();
        let phased = |rounds: u32| {
            diagnose(&host.agent_config(), rounds, INTERVAL, |round| {
                host.set_memory_used(if round < 4 { 95 } else { 40 });
                Some(at(u64::from(round)))
            })
            .unwrap()
        };
        let before = phased(4);
        let rules: Vec<&str> =
            before.findings.iter().map(|finding| finding.rule.as_str()).collect();
        assert!(rules.contains(&"memory.high_usage"), "{rules:?}");
        let after = phased(12);
        assert_eq!(after.findings.len(), 0, "{:?}", after.findings);
    }

    #[test]
    fn an_interrupted_run_reports_what_it_collected_and_says_it_was_cut_short() {
        let host = Host::new();
        host.set_memory_used(40);
        let report = diagnose(&host.agent_config(), 6, INTERVAL, |round| {
            (round < 3).then(|| at(u64::from(round)))
        })
        .unwrap();
        assert_eq!((report.run.completed_rounds, report.run.interrupted), (3, true));
        let shown = text(&report);
        assert!(shown.starts_with("sysora diagnose: interrupted after 3 of 6 rounds, "), "{shown}");
        assert!(shown.contains("The run was interrupted after 3 of 6 rounds."), "{shown}");
        assert!(!shown.contains("Rates need two rounds"), "{shown}");
    }

    #[test]
    fn a_run_stopped_before_any_round_still_produces_a_report_without_inventing_data() {
        let host = Host::new();
        let report = diagnose(&host.agent_config(), 6, INTERVAL, |_| None).unwrap();
        assert_eq!((report.run.completed_rounds, report.run.elapsed_millis), (0, 0));
        assert_eq!(report.findings.len(), 0);
        assert_eq!(report.status.ticks, 0);
        assert!(report.limits.iter().any(|limit| limit.contains("Rates need two rounds")));
    }

    #[test]
    fn the_run_writes_nothing_even_when_the_configuration_names_files() {
        let host = Host::new();
        host.set_memory_used(95);
        let config = host.agent_config();
        assert!(!config.sinks.is_empty() && config.status.enabled);
        let report = diagnose(&config, 6, INTERVAL, |round| Some(at(u64::from(round)))).unwrap();
        assert_eq!(report.run.completed_rounds, 6);
        assert!(!host.records_path().exists());
        assert!(!host.status_path().exists());
    }

    #[test]
    fn the_bounded_configuration_keeps_the_stale_limit_valid_for_a_long_interval() {
        let host = Host::new();
        let base = host.agent_config();
        let long = Duration::from_secs(3_600);
        let config: Config = bounded(&base, long);
        assert_eq!(config.agent.interval, long);
        assert_eq!(config.store.stale_after, long * 3);
        assert_eq!(config.sinks, Vec::new());
        assert!(!config.status.enabled && !config.recorder.enabled);
        config.validate().unwrap();
        assert_eq!(bounded(&base, INTERVAL).store.stale_after, base.store.stale_after);
    }

    #[test]
    fn hotspots_rank_fresh_series_by_value_and_ignore_stale_and_unlabelled_ones() {
        let mut store = SeriesStore::new(StoreLimits::default());
        let mut samples = Vec::new();
        for (index, bytes) in [5.0, 9.0, 1.0, 7.0, 3.0, 8.0, 2.0].into_iter().enumerate() {
            samples.push(sample(
                "cgroup.memory_working_set_bytes",
                Unit::Bytes,
                bytes * 1_048_576.0,
                30,
                ("cgroup", &format!("/unit-{index}")),
            ));
        }
        samples.push(sample(
            "cgroup.memory_working_set_bytes",
            Unit::Bytes,
            99e9,
            5,
            ("cgroup", "/old"),
        ));
        samples.push(sample(
            "cgroup.memory_working_set_bytes",
            Unit::Bytes,
            98e9,
            30,
            ("other", "/x"),
        ));
        samples.push(sample("cgroup.cpu_usage_cores", Unit::Cores, 1.5, 30, ("cgroup", "/busy")));
        samples.push(sample("fs.used_percent", Unit::Percent, 97.5, 30, ("mount", "/")));
        samples.push(sample("disk.busy_percent", Unit::Percent, 12.0, 30, ("device", "sda")));
        samples.push(sample("pressure.some_avg10", Unit::Percent, 4.0, 30, ("resource", "memory")));
        store.ingest(&samples);

        let found = hotspots(&store, at(3), INTERVAL);
        let memory: Vec<(&str, f64)> = found
            .memory_by_cgroup
            .iter()
            .map(|row| (row.subject.as_str(), row.value / 1_048_576.0))
            .collect();
        assert_eq!(
            memory,
            [
                ("/unit-1", 9.0),
                ("/unit-5", 8.0),
                ("/unit-3", 7.0),
                ("/unit-0", 5.0),
                ("/unit-4", 3.0)
            ]
        );
        assert_eq!(found.cpu_by_cgroup.len(), 1);
        assert_eq!(found.cpu_by_cgroup[0].quantity, Quantity::Cores);
        assert_eq!(found.filesystems[0].subject, "/");
        assert_eq!(found.disks[0].subject, "sda");
        assert_eq!(found.pressure[0].subject, "memory");
    }

    #[test]
    fn hotspots_render_with_their_units_and_say_when_nothing_was_measured() {
        let host = Host::new();
        host.set_memory_used(40);
        let report = run(&host, 3);
        let shown = text(&report);
        assert_eq!(shown.matches("none measured").count(), 5, "{shown}");

        let mut store = SeriesStore::new(StoreLimits::default());
        store.ingest(&[
            sample(
                "cgroup.memory_working_set_bytes",
                Unit::Bytes,
                1_610_612_736.0,
                3,
                ("cgroup", "/a"),
            ),
            sample("cgroup.cpu_usage_cores", Unit::Cores, 0.25, 3, ("cgroup", "/a")),
            sample("fs.used_percent", Unit::Percent, 97.5, 3, ("mount", "/")),
        ]);
        let mut with_data = run(&host, 3);
        with_data.hotspots =
            hotspots(&store, at(0).saturating_add(Duration::from_secs(3)), INTERVAL);
        let shown = text(&with_data);
        assert!(shown.contains("1.5 GiB  /a"), "{shown}");
        assert!(shown.contains("0.25 cores  /a"), "{shown}");
        assert!(shown.contains("97.5%  /"), "{shown}");
    }

    #[test]
    fn sources_that_could_not_be_read_are_grouped_instead_of_listed_signal_by_signal() {
        let host = Host::new();
        host.set_memory_used(40);
        let mut report = run(&host, 3);
        let denied = |mount: usize, signal: &str| CapabilityReport {
            source: "filesystem".to_owned(),
            signal: Some(format!("{signal}{{mount=\"/m{mount}\"}}")),
            state: CapabilityState::Denied,
            reason: Some(Reason::new(
                ReasonCode::PermissionDenied,
                format!("statvfs on /m{mount}"),
            )),
            since: at(0),
        };
        report.status.capabilities = (0..5)
            .flat_map(|mount| {
                ["fs.used_percent", "fs.size_bytes"].map(|signal| denied(mount, signal))
            })
            .collect();
        report.status.capabilities.push(CapabilityReport {
            source: "pressure".to_owned(),
            signal: Some("pressure.full_avg10".to_owned()),
            state: CapabilityState::Unsupported,
            reason: Some(Reason::new(ReasonCode::UndefinedByKernel, "undefined for cpu")),
            since: at(0),
        });
        report.status.capabilities.push(CapabilityReport {
            source: "memory".to_owned(),
            signal: None,
            state: CapabilityState::Available,
            reason: None,
            since: at(0),
        });
        let shown = text(&report);
        assert!(shown.contains("\nnot assessed\n"), "{shown}");
        assert!(
            shown.contains("filesystem  denied       10       permission_denied: statvfs on /m0"),
            "{shown}"
        );
        assert!(
            shown.contains(
                "pressure    unsupported  1        undefined_by_kernel: undefined for cpu"
            ),
            "{shown}"
        );
        assert_eq!(shown.matches("statvfs").count(), 1, "{shown}");
        assert!(!shown.contains("memory  "), "{shown}");

        report.status.capabilities.clear();
        assert!(text(&report).contains("\nnot assessed\n  every source is available\n"));
    }

    #[test]
    fn the_json_report_has_the_run_the_status_the_findings_and_the_limits() {
        let host = Host::new();
        host.set_memory_used(95);
        let report = run(&host, 6);
        let value: Value = serde_json::to_value(&report).unwrap();
        assert_eq!(value["run"]["completed_rounds"], 6);
        assert_eq!(value["run"]["interval"], "10s");
        assert_eq!(value["run"]["interrupted"], false);
        assert_eq!(value["status"]["version"], env!("CARGO_PKG_VERSION"));
        assert!(value["findings"].is_array());
        assert!(value["hotspots"]["memory_by_cgroup"].is_array());
        assert_eq!(value["limits"].as_array().unwrap().len(), 2);
    }
}
