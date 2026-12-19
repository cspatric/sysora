use std::io::{self, Write};
use std::time::Duration;

use sysora_agent::{
    BaselineStatus, GovernorStatus, Level as GovernorLevel, Reload, ReloadOutcome, StatusReport,
    WindowSummary,
};
use sysora_telemetry::{Timestamp, lossy_f64};

use super::doctor::{Check, Level};
use crate::render::{self, Table};

fn percent(ratio: f64) -> String {
    format!("{:.1}%", ratio * 100.0)
}

fn window_line(window: &WindowSummary) -> String {
    let cpu = match (window.cpu_ratio, window.cpu_percent) {
        (Some(ratio), Some(used)) => {
            format!("cpu {} of its budget ({}% of one core)", percent(ratio), render::number(used))
        }
        _ => "cpu not measured".to_owned(),
    };
    let memory = match (window.memory_ratio, window.rss_bytes) {
        (Some(ratio), Some(bytes)) => {
            format!("memory {} ({})", percent(ratio), render::bytes(lossy_f64(bytes)))
        }
        _ => "memory not measured".to_owned(),
    };
    format!(
        "last window: {cpu}, {memory}, rounds {} of their limit ({}), queues {} full",
        percent(window.round_ratio),
        render::micros(Duration::from_micros(window.mean_round_micros)),
        percent(window.queue_fill)
    )
}

fn missing(governor: &GovernorStatus) -> Option<String> {
    let mut names = Vec::new();
    if !governor.measured.cpu {
        names.push("cpu");
    }
    if !governor.measured.memory {
        names.push("memory");
    }
    (!names.is_empty()).then(|| names.join(" and "))
}

fn shed(governor: &GovernorStatus) -> Option<String> {
    let mut names = Vec::new();
    if governor.shed.models {
        names.push("the models");
    }
    if governor.shed.tiers {
        names.push("the long-horizon tiers");
    }
    (!names.is_empty()).then(|| names.join(" and "))
}

pub(super) fn write_summary(
    out: &mut dyn Write,
    report: &StatusReport,
    now: Timestamp,
) -> io::Result<()> {
    if let Some(reason) = &report.stopped_reason {
        writeln!(out, "stopped      by the governor: {reason}")?;
    }
    let Some(governor) = &report.governor else {
        return writeln!(out, "governor     not reported by this version of the agent");
    };
    let state = &governor.report;
    if !state.enabled {
        return writeln!(out, "governor     off, budget.governor is false");
    }
    let since = state.since.map_or_else(String::new, |at| {
        format!(" for {}", render::duration(now.duration_since(at)))
    });
    writeln!(
        out,
        "governor     {}{since}, {} windows of {} rounds, {} level changes",
        state.level, state.windows, state.rounds_per_window, state.transitions
    )?;
    if state.level != GovernorLevel::Normal
        && let Some(reason) = &state.reason
    {
        writeln!(out, "             {reason}")?;
    }
    if let Some(window) = &state.last_window {
        writeln!(out, "             {}", window_line(window))?;
    }
    if let Some(names) = missing(governor) {
        writeln!(
            out,
            "             not measured: {names}, the agent cannot read its own /proc/self"
        )?;
    }
    if let Some(names) = shed(governor) {
        writeln!(out, "             stopped by the governor: {names}")?;
    }
    Ok(())
}

pub(super) fn write_history(out: &mut dyn Write, report: &StatusReport) -> io::Result<()> {
    let Some(history) = &report.history else {
        return Ok(());
    };
    let suspended = if history.tiers_suspended { ", suspended by the governor" } else { "" };
    writeln!(
        out,
        "history      {} series in {} buckets, {} of at most {}{suspended}",
        history.tiers_series,
        history.tiers_buckets,
        render::bytes(lossy_f64(history.tiers_bytes)),
        render::bytes(lossy_f64(history.tiers_declared_bytes))
    )?;
    let baselines = match &history.baselines {
        BaselineStatus::Disabled => return Ok(()),
        BaselineStatus::Missing => "no file yet".to_owned(),
        BaselineStatus::Loaded { series, buckets, saved_at } => {
            format!(
                "loaded {series} series and {buckets} buckets saved at {}",
                render::utc(*saved_at)
            )
        }
        BaselineStatus::Ignored { reason } => format!("the file was ignored: {reason}"),
    };
    writeln!(out, "             baselines: {baselines}, {} saves", history.baseline_saves)?;
    if let Some(error) = &history.baseline_last_error {
        writeln!(out, "             the last save failed: {error}")?;
    }
    Ok(())
}

fn last_reload(last: &Reload) -> String {
    match last.outcome {
        ReloadOutcome::Applied => format!("applied {}", last.applied.join(", ")),
        ReloadOutcome::Unchanged => "found nothing to change".to_owned(),
        ReloadOutcome::Rejected => "rejected".to_owned(),
    }
}

pub(super) fn write_reload(out: &mut dyn Write, report: &StatusReport) -> io::Result<()> {
    let Some(reload) = &report.reload else {
        return Ok(());
    };
    let last = reload.last.as_ref().map_or_else(String::new, |last| {
        format!(", last {} at {}", last_reload(last), render::utc(last.at))
    });
    writeln!(out, "reload       {} attempts, {} rejected{last}", reload.attempts, reload.failures)?;
    if let Some(last) = &reload.last {
        if let Some(error) = &last.error {
            writeln!(out, "             {error}")?;
        }
        if !last.restart_required.is_empty() {
            writeln!(
                out,
                "             needs a restart to take effect: {}",
                last.restart_required.join(", ")
            )?;
        }
    }
    Ok(())
}

pub(super) fn write_schedule(out: &mut dyn Write, report: &StatusReport) -> io::Result<()> {
    if report.schedule.is_empty() {
        return Ok(());
    }
    writeln!(out, "\nschedule")?;
    let mut table = Table::new(&["NAME", "CLASS", "EVERY", "PERIOD", "STATE"]);
    for source in &report.schedule {
        let (every, period, state) = match &source.pause {
            Some(pause) => (
                "-".to_owned(),
                "-".to_owned(),
                format!("paused by {}: {}", pause.by, pause.reason),
            ),
            None => (source.every.to_string(), render::duration(source.period), "runs".to_owned()),
        };
        table.row(vec![source.name.clone(), source.class.to_string(), every, period, state]);
    }
    table.write(out, 2)
}

pub(super) fn write_flow(out: &mut dyn Write, report: &StatusReport) -> io::Result<()> {
    if report.flow.is_empty() {
        return Ok(());
    }
    writeln!(out, "\nflow")?;
    let mut table = Table::new(&[
        "SINK",
        "QUEUE",
        "HIGHEST",
        "ENQUEUED",
        "DELIVERED",
        "DROPPED",
        "FAILED",
        "ABANDONED",
        "LAST BATCH",
    ]);
    for flow in &report.flow {
        table.row(vec![
            flow.name.clone(),
            format!("{} of {}", flow.depth, flow.capacity),
            flow.high_water.to_string(),
            flow.enqueued.to_string(),
            flow.delivered.to_string(),
            flow.dropped.to_string(),
            flow.errors.to_string(),
            flow.abandoned.to_string(),
            flow.last_latency_micros.map_or_else(
                || "-".to_owned(),
                |micros| render::micros(Duration::from_micros(micros)),
            ),
        ]);
    }
    table.write(out, 2)
}

pub(super) fn write_stages(out: &mut dyn Write, report: &StatusReport) -> io::Result<()> {
    if report.stages.is_empty() {
        return Ok(());
    }
    writeln!(out, "\nstages")?;
    let mut table = Table::new(&["STAGE", "LAST", "CPU"]);
    for stage in &report.stages {
        table.row(vec![
            stage.stage.as_str().to_owned(),
            render::micros(stage.last),
            stage.cpu_percent.map_or_else(|| "-".to_owned(), |cpu| format!("{cpu:.3}%")),
        ]);
    }
    table.write(out, 2)
}

pub(super) fn write_caps(out: &mut dyn Write, report: &StatusReport) -> io::Result<()> {
    if report.caps.is_empty() {
        return Ok(());
    }
    writeln!(out, "\ncaps")?;
    let mut table = Table::new(&["CAP", "LIMIT", "HITS"]);
    for cap in &report.caps {
        table.row(vec![cap.cap.clone(), cap.limit.to_string(), cap.hits.to_string()]);
    }
    table.write(out, 2)
}

pub(super) fn stopped(report: &StatusReport) -> Option<Check> {
    report.stopped_reason.as_ref().map(|reason| {
        Check::new(Level::Warn, "governor", format!("the agent stopped itself: {reason}"))
    })
}

fn reload_check(report: &StatusReport) -> Option<Check> {
    let reload = report.reload.as_ref()?;
    let last = reload.last.as_ref()?;
    if let Some(error) = &last.error {
        return Some(Check::new(
            Level::Warn,
            "reload",
            format!(
                "the last reload was rejected and the agent kept the previous configuration: {error}"
            ),
        ));
    }
    if !last.restart_required.is_empty() {
        return Some(Check::new(
            Level::Warn,
            "reload",
            format!(
                "the file differs from what runs in {}, which need a restart",
                last.restart_required.join(", ")
            ),
        ));
    }
    Some(Check::new(
        Level::Pass,
        "reload",
        format!("{} reloads, the last {}", reload.attempts, last_reload(last)),
    ))
}

pub(super) fn checks(report: &StatusReport, now: Timestamp) -> Vec<Check> {
    let mut checks = Vec::new();
    checks.extend(reload_check(report));
    let Some(governor) = &report.governor else {
        return checks;
    };
    let state = &governor.report;
    if !state.enabled {
        checks.push(Check::new(Level::Info, "governor", "off, budget.governor is false"));
    } else if state.level == GovernorLevel::Normal {
        checks.push(Check::new(
            Level::Pass,
            "governor",
            format!("normal, {} windows measured", state.windows),
        ));
    } else {
        let since = state.since.map_or_else(String::new, |at| {
            format!(" for {}", render::duration(now.duration_since(at)))
        });
        let reason = state.reason.clone().unwrap_or_default();
        checks.push(Check::new(
            Level::Warn,
            "governor",
            format!("{}{since}: {reason}", state.level),
        ));
    }
    if state.enabled
        && let Some(names) = missing(governor)
    {
        checks.push(Check::new(
            Level::Warn,
            "governor measurements",
            format!("{names} are not measured, the agent cannot read its own /proc/self"),
        ));
    }
    for source in report.schedule.iter().filter(|source| source.is_paused()) {
        if let Some(pause) = &source.pause {
            checks.push(Check::new(
                Level::Warn,
                format!("source {}", source.name),
                format!("paused by {}: {}", pause.by, pause.reason),
            ));
        }
    }
    for flow in &report.flow {
        let lost = flow.dropped + flow.abandoned;
        if lost > 0 || flow.errors > 0 {
            checks.push(Check::new(
                Level::Warn,
                format!("sink {}", flow.name),
                format!(
                    "{} records dropped, {} abandoned, {} failed batches",
                    flow.dropped, flow.abandoned, flow.errors
                ),
            ));
        }
    }
    for cap in report.caps.iter().filter(|cap| cap.hits > 0) {
        checks.push(Check::new(
            Level::Warn,
            format!("cap {}", cap.cap),
            format!("{} items refused or left out, the limit is {}", cap.hits, cap.limit),
        ));
    }
    checks
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sysora_agent::{
        Agent, BaselineStatus, CapReport, Level as GovernorLevel, Reload, ReloadOutcome,
        ReloadStatus, SinkFlow, StatusFile, StatusReport,
    };
    use sysora_collectors::Pause;
    use sysora_telemetry::Timestamp;

    use super::{
        checks, stopped, write_caps, write_flow, write_history, write_reload, write_schedule,
        write_stages, write_summary,
    };
    use crate::commands::doctor::{Check, Level};
    use crate::testing::{Host, at};

    fn calm_report(host: &Host) -> StatusReport {
        let config = host.run_agent(&[(30, 3)]);
        StatusFile::new(&config.status.path).read().unwrap()
    }

    fn overloaded_report(host: &Host) -> StatusReport {
        let config = host.agent_config();
        let mut agent = Agent::new(config.clone()).unwrap();
        for round in 0..8 {
            host.set_cpu_ticks(round * 5_000);
            agent.tick(at(round));
        }
        StatusFile::new(&config.status.path).read().unwrap()
    }

    fn text(write: impl FnOnce(&mut Vec<u8>) -> std::io::Result<()>) -> String {
        let mut out = Vec::new();
        write(&mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    fn now() -> Timestamp {
        at(8).saturating_add(Duration::from_secs(5))
    }

    fn find<'a>(checks: &'a [Check], name: &str) -> Option<&'a Check> {
        checks.iter().find(|check| check.name == name)
    }

    #[test]
    fn a_calm_agent_reports_the_normal_level_and_what_it_cannot_measure() {
        let host = Host::new();
        let report = calm_report(&host);
        let summary = text(|out| write_summary(out, &report, now()));
        assert!(summary.starts_with("governor     normal"), "{summary}");
        assert!(summary.contains("0 level changes"), "{summary}");
        assert!(
            summary
                .contains("not measured: cpu and memory, the agent cannot read its own /proc/self"),
            "{summary}"
        );
        assert!(!summary.contains("stopped"), "{summary}");
        let verdict = checks(&report, now());
        assert_eq!(find(&verdict, "governor").unwrap().level, Level::Pass);
        assert_eq!(find(&verdict, "governor measurements").unwrap().level, Level::Warn);
    }

    #[test]
    fn an_overloaded_agent_shows_its_level_the_reason_and_every_paused_source() {
        let host = Host::new();
        let report = overloaded_report(&host);
        let governor = report.governor.as_ref().unwrap();
        assert_eq!(governor.report.level, GovernorLevel::Safe);

        let summary = text(|out| write_summary(out, &report, now()));
        assert!(summary.contains("governor     safe for"), "{summary}");
        assert!(summary.contains("cpu reached its hard cap"), "{summary}");
        assert!(summary.contains("last window: cpu "), "{summary}");
        assert!(summary.contains("stopped by the governor: the models"), "{summary}");

        let schedule = text(|out| write_schedule(out, &report));
        assert!(
            schedule.contains("paused by governor: the safe level pauses C2 sources"),
            "{schedule}"
        );
        assert!(
            schedule.contains("paused by governor: the safe level pauses C1 sources"),
            "{schedule}"
        );
        let memory = schedule.lines().find(|line| line.trim_start().starts_with("memory")).unwrap();
        assert!(memory.contains("runs"), "{memory}");
        let filesystem =
            schedule.lines().find(|line| line.trim_start().starts_with("filesystem")).unwrap();
        let cells: Vec<&str> = filesystem.split_whitespace().collect();
        assert_eq!(&cells[2..4], ["-", "-"], "{filesystem}");

        let verdict = checks(&report, now());
        assert_eq!(find(&verdict, "governor").unwrap().level, Level::Warn);
        assert!(find(&verdict, "governor").unwrap().detail.starts_with("safe for "));
        let paused = find(&verdict, "source cgroup").unwrap();
        assert_eq!(paused.level, Level::Warn);
        assert!(paused.detail.starts_with("paused by governor: "), "{}", paused.detail);
        assert!(find(&verdict, "source memory").is_none());
    }

    #[test]
    fn a_governor_that_is_off_says_so_and_is_not_a_warning() {
        let host = Host::new();
        let mut report = calm_report(&host);
        report.governor.as_mut().unwrap().report.enabled = false;
        let summary = text(|out| write_summary(out, &report, now()));
        assert!(summary.contains("governor     off, budget.governor is false"), "{summary}");
        let verdict = checks(&report, now());
        assert_eq!(find(&verdict, "governor").unwrap().level, Level::Info);
        assert!(find(&verdict, "governor measurements").is_none());
    }

    #[test]
    fn a_status_file_from_an_agent_without_a_governor_is_still_readable() {
        let host = Host::new();
        let mut report = calm_report(&host);
        report.governor = None;
        report.schedule.clear();
        report.flow.clear();
        report.stages.clear();
        report.caps.clear();
        assert!(
            text(|out| write_summary(out, &report, now())).contains("not reported by this version")
        );
        assert_eq!(text(|out| write_schedule(out, &report)), "");
        assert_eq!(text(|out| write_flow(out, &report)), "");
        assert_eq!(text(|out| write_stages(out, &report)), "");
        assert_eq!(text(|out| write_caps(out, &report)), "");
        assert_eq!(checks(&report, now()), Vec::new());
    }

    #[test]
    fn the_tables_show_queues_stages_and_caps_with_a_dash_where_nothing_was_measured() {
        let host = Host::new();
        let report = calm_report(&host);
        let flow = text(|out| write_flow(out, &report));
        assert!(flow.contains("SINK"), "{flow}");
        assert!(flow.contains("1024"), "{flow}");
        let stages = text(|out| write_stages(out, &report));
        for stage in ["collect", "store", "evaluate", "deliver", "status"] {
            assert!(stages.contains(stage), "{stages}");
        }
        let caps = text(|out| write_caps(out, &report));
        assert!(caps.contains("store.max_series"), "{caps}");
        assert!(caps.contains("flow.sink_queue_records"), "{caps}");
        let never = SinkFlow {
            name: "slow".to_owned(),
            depth: 0,
            capacity: 8,
            high_water: 0,
            enqueued: 0,
            delivered: 0,
            dropped: 0,
            errors: 0,
            abandoned: 0,
            last_latency_micros: None,
        };
        let mut report = report;
        report.flow = vec![never];
        let flow = text(|out| write_flow(out, &report));
        let row = flow.lines().find(|line| line.trim_start().starts_with("slow")).unwrap();
        assert!(row.trim_end().ends_with(" -"), "{row}");
    }

    #[test]
    fn dropped_records_and_capped_items_are_warnings_with_the_counts() {
        let host = Host::new();
        let mut report = calm_report(&host);
        report.flow = vec![SinkFlow {
            name: "stdout".to_owned(),
            depth: 3,
            capacity: 8,
            high_water: 8,
            enqueued: 40,
            delivered: 30,
            dropped: 7,
            errors: 2,
            abandoned: 0,
            last_latency_micros: Some(120),
        }];
        report.caps = vec![
            CapReport { cap: "collectors.disk.max_devices".to_owned(), limit: 32, hits: 5 },
            CapReport { cap: "store.max_series".to_owned(), limit: 4_096, hits: 0 },
        ];
        let verdict = checks(&report, now());
        let sink = find(&verdict, "sink stdout").unwrap();
        assert_eq!(sink.level, Level::Warn);
        assert_eq!(sink.detail, "7 records dropped, 0 abandoned, 2 failed batches");
        let cap = find(&verdict, "cap collectors.disk.max_devices").unwrap();
        assert_eq!(cap.detail, "5 items refused or left out, the limit is 32");
        assert!(find(&verdict, "cap store.max_series").is_none());
    }

    #[test]
    fn a_pause_that_is_not_the_governors_is_named_for_who_set_it() {
        let host = Host::new();
        let mut report = calm_report(&host);
        report.schedule[0].pause = Some(Pause::new("operator", "maintenance"));
        let schedule = text(|out| write_schedule(out, &report));
        assert!(schedule.contains("paused by operator: maintenance"), "{schedule}");
        let verdict = checks(&report, now());
        let name = format!("source {}", report.schedule[0].name);
        assert_eq!(find(&verdict, &name).unwrap().detail, "paused by operator: maintenance");
    }

    #[test]
    fn a_stop_by_the_governor_is_shown_with_its_reason() {
        let host = Host::new();
        let mut report = calm_report(&host);
        report.stopped_reason = Some("memory stayed above the hard cap".to_owned());
        let summary = text(|out| write_summary(out, &report, now()));
        assert!(
            summary.starts_with("stopped      by the governor: memory stayed above the hard cap\n"),
            "{summary}"
        );
        let check = stopped(&report).unwrap();
        assert_eq!(check.level, Level::Warn);
        assert_eq!(check.detail, "the agent stopped itself: memory stayed above the hard cap");
        assert_eq!(stopped(&calm_report(&Host::new())), None);
    }

    fn with_reload(mut report: StatusReport, last: Reload, failures: u64) -> StatusReport {
        report.reload = Some(ReloadStatus { attempts: 3, failures, last: Some(last) });
        report
    }

    fn reloaded(
        outcome: ReloadOutcome,
        applied: &[&str],
        restart: &[&str],
        error: Option<&str>,
    ) -> Reload {
        Reload {
            at: at(6),
            outcome,
            applied: applied.iter().map(|name| (*name).to_owned()).collect(),
            restart_required: restart.iter().map(|name| (*name).to_owned()).collect(),
            error: error.map(str::to_owned),
        }
    }

    #[test]
    fn the_history_line_shows_the_tiers_and_what_became_of_the_baseline_file() {
        let host = Host::new();
        let mut report = calm_report(&host);
        let shown = text(|out| write_history(out, &report));
        assert!(shown.starts_with("history      "), "{shown}");
        assert!(shown.contains("series in"), "{shown}");
        assert!(!shown.contains("baselines:"), "{shown}");
        let mut history = report.history.clone().unwrap();
        history.baselines = BaselineStatus::Ignored {
            reason: "the content does not match its checksum".to_owned(),
        };
        history.tiers_suspended = true;
        history.baseline_last_error = Some("permission denied".to_owned());
        report.history = Some(history);
        let shown = text(|out| write_history(out, &report));
        assert!(shown.contains("suspended by the governor"), "{shown}");
        assert!(shown.contains("the file was ignored: the content does not match"), "{shown}");
        assert!(shown.contains("the last save failed: permission denied"), "{shown}");
        report.history = None;
        assert_eq!(text(|out| write_history(out, &report)), "");
    }

    #[test]
    fn an_agent_that_never_reloaded_says_nothing_about_reloads() {
        let host = Host::new();
        let report = calm_report(&host);
        assert_eq!(text(|out| write_reload(out, &report)), "");
        assert!(find(&checks(&report, now()), "reload").is_none());
    }

    #[test]
    fn a_reload_is_shown_with_its_result_and_the_sections_that_need_a_restart() {
        let host = Host::new();
        let applied = with_reload(
            calm_report(&host),
            reloaded(ReloadOutcome::Applied, &["schedule", "budget"], &["store"], None),
            1,
        );
        let shown = text(|out| write_reload(out, &applied));
        assert!(
            shown.starts_with(
                "reload       3 attempts, 1 rejected, last applied schedule, budget at "
            ),
            "{shown}"
        );
        assert!(shown.contains("needs a restart to take effect: store"), "{shown}");
        let check = find(&checks(&applied, now()), "reload").cloned().unwrap();
        assert_eq!(check.level, Level::Warn);
        assert!(check.detail.contains("store"), "{}", check.detail);
    }

    #[test]
    fn a_rejected_reload_is_a_warning_with_the_reason() {
        let host = Host::new();
        let rejected = with_reload(
            calm_report(&host),
            reloaded(ReloadOutcome::Rejected, &[], &[], Some("unknown field `agnet`")),
            2,
        );
        let shown = text(|out| write_reload(out, &rejected));
        assert!(shown.contains("last rejected"), "{shown}");
        assert!(shown.contains("unknown field `agnet`"), "{shown}");
        let check = find(&checks(&rejected, now()), "reload").cloned().unwrap();
        assert_eq!(check.level, Level::Warn);
        assert!(check.detail.contains("kept the previous configuration"), "{}", check.detail);
    }

    #[test]
    fn a_reload_that_changed_something_or_nothing_passes_the_check() {
        let host = Host::new();
        let fine =
            with_reload(calm_report(&host), reloaded(ReloadOutcome::Unchanged, &[], &[], None), 0);
        let check = find(&checks(&fine, now()), "reload").cloned().unwrap();
        assert_eq!(check.level, Level::Pass);
        assert!(check.detail.contains("3 reloads"), "{}", check.detail);
    }
}
