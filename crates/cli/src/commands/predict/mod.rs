use std::collections::BTreeSet;
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use sysora_agent::{Config, StatusFile};
use sysora_observers::trend::{
    Answer, Method, Settings, Shortage, Target, Unfitted, exhaustion_limit, forecast,
};
use sysora_observers::{History, HistoryMode, Source, select_history};
use sysora_telemetry::Timestamp;
use thiserror::Error;

use crate::args::{Format, MethodChoice, PredictArgs};
use crate::history::{latest_findings, record_files};
use crate::{CliError, Outcome};

mod explain;
mod report;
mod select;
mod source;
#[cfg(test)]
mod tests;
mod view;

pub use select::SelectError;
pub use source::SourceError;

use report::{AgentFinding, HistoryReport, LimitReport, LimitSource, Report, SeriesReport};
use select::{Selection, parse_limit};
use source::{Found, Limits, Loaded};

const MIN_LOOKBACK: Duration = Duration::from_secs(3_600);
const MAX_LOOKBACK: Duration = Duration::from_secs(7 * 24 * 3_600);
const LOOKBACK_PER_HORIZON: u32 = 4;
const FORECAST_OBSERVER: &str = "forecast";

#[derive(Debug, Error)]
pub enum PredictError {
    #[error(transparent)]
    Select(#[from] SelectError),
    #[error(transparent)]
    Source(#[from] SourceError),
    #[error(
        "there is no trace to read: the recorder is not enabled in the configuration and --trace was not given, enable [recorder] and let the agent run, or pass --trace PATH"
    )]
    NoRecorder,
    #[error(
        "--limit gives one number but the selection holds {count} metrics ({names}), name one with --series"
    )]
    LimitNeedsOneMetric { count: usize, names: String },
}

pub(crate) fn default_lookback(horizon: Duration) -> Duration {
    horizon.saturating_mul(LOOKBACK_PER_HORIZON).clamp(MIN_LOOKBACK, MAX_LOOKBACK)
}

fn method_of(choice: MethodChoice) -> Method {
    match choice {
        MethodChoice::Auto => Method::Auto,
        MethodChoice::Robust => Method::Robust,
        MethodChoice::Damped => Method::Damped,
    }
}

struct Plan {
    trace: PathBuf,
    selection: Selection,
    horizon: Duration,
    lookback: Duration,
    method: MethodChoice,
    limit: Option<String>,
    json: bool,
    records: Vec<PathBuf>,
}

impl Plan {
    fn of(config: &Config, args: &PredictArgs) -> Result<Self, PredictError> {
        let trace = match (&args.trace, config.recorder.enabled) {
            (Some(path), _) => path.clone(),
            (None, true) => config.recorder.path.clone(),
            (None, false) if config.recorder.path.exists() => config.recorder.path.clone(),
            (None, false) => return Err(PredictError::NoRecorder),
        };
        Ok(Self {
            trace,
            selection: Selection::new(&args.series, &args.mount)?,
            horizon: args.horizon,
            lookback: args.lookback.unwrap_or_else(|| default_lookback(args.horizon)),
            method: args.method,
            limit: args.limit.clone(),
            json: args.json || args.format == Format::Json,
            records: args.records.clone(),
        })
    }
}

pub(crate) fn execute(
    config: &Config,
    args: &PredictArgs,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<Outcome, CliError> {
    run(config, args, &Limits::default(), out, err)
}

fn run(
    config: &Config,
    args: &PredictArgs,
    limits: &Limits,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let plan = Plan::of(config, args)?;
    let files = source::trace_files(&plan.trace).map_err(PredictError::from)?;
    let loaded = source::load(&files, &plan.selection, limits).map_err(PredictError::from)?;
    let limit = limit_override(&plan, &loaded)?;
    let mut report = build(config, &plan, &loaded, limit, err)?;
    attach_agent_findings(&plan, &mut report, err)?;
    if plan.json {
        serde_json::to_writer_pretty(&mut *out, &report)?;
        writeln!(out)?;
    } else {
        view::write(out, &report)?;
    }
    Ok(if report.exhausting_within_horizon > 0 { Outcome::Exhausting } else { Outcome::Success })
}

fn limit_override(plan: &Plan, loaded: &Loaded) -> Result<Option<f64>, PredictError> {
    let Some(text) = &plan.limit else { return Ok(None) };
    let names: BTreeSet<&str> = loaded.series.iter().map(|found| found.key.name()).collect();
    let mut units = loaded.series.iter();
    match (names.len(), units.next()) {
        (1, Some(first)) => Ok(Some(parse_limit(text, first.key.name(), first.unit)?)),
        (count, _) => Err(PredictError::LimitNeedsOneMetric {
            count,
            names: names.into_iter().collect::<Vec<_>>().join(", "),
        }),
    }
}

fn settings_of(plan: &Plan) -> Settings {
    Settings::default().method(method_of(plan.method))
}

fn history_report(loaded: &Loaded) -> HistoryReport {
    let coverage = &loaded.coverage;
    HistoryReport {
        files: coverage.files,
        rounds: coverage.rounds,
        from: coverage.first,
        to: coverage.last,
        interval_seconds: coverage.interval.map(|interval| interval.as_secs_f64()),
        truncated: coverage.truncated,
    }
}

fn build(
    config: &Config,
    plan: &Plan,
    loaded: &Loaded,
    limit: Option<f64>,
    err: &mut dyn Write,
) -> Result<Report, CliError> {
    let settings = settings_of(plan);
    let now = loaded.coverage.last;
    let mut series: Vec<SeriesReport> = loaded
        .series
        .iter()
        .map(|found| predict_series(plan, loaded, found, limit, now, &settings))
        .collect();
    let unmatched: Vec<usize> = (0..plan.selection.patterns().len())
        .filter(|index| !loaded.selected.get(*index).copied().unwrap_or(false))
        .collect();
    if !unmatched.is_empty() {
        let status = StatusFile::new(&config.status.path).read();
        if let Err(error) = &status {
            writeln!(err, "note: the status file cannot explain the missing series: {error}")?;
        }
        let context = explain::Context {
            status: status.as_ref().ok(),
            selected_mounts: plan.selection.mounts(),
            seen_mounts: &loaded.mounts,
        };
        for index in unmatched {
            let pattern = &plan.selection.patterns()[index];
            let name_matched = loaded.named.get(index).copied().unwrap_or(false);
            let explained = explain::explain(pattern, name_matched, &context);
            series.push(report::missing(pattern.text(), explained));
        }
    }
    let exhausting = series.iter().filter(|entry| entry.exhausting).count();
    Ok(Report {
        history: history_report(loaded),
        horizon_seconds: plan.horizon.as_secs(),
        lookback_seconds: plan.lookback.as_secs(),
        method: plan.method.as_str(),
        series,
        exhausting_within_horizon: exhausting,
        notes: notes(loaded),
    })
}

fn notes(loaded: &Loaded) -> Vec<String> {
    let mut notes = Vec::new();
    if loaded.dropped > 0 {
        let more = if loaded.dropped_capped { "at least " } else { "" };
        notes.push(format!(
            "{more}{} more series matched and were not read, only {} are, narrow the selection with --series or --mount",
            loaded.dropped,
            loaded.series.len()
        ));
    }
    if loaded.coverage.rounds == 0 {
        notes.push("the trace holds no rounds".to_owned());
    }
    notes
}

fn predict_series(
    plan: &Plan,
    loaded: &Loaded,
    found: &Found,
    override_limit: Option<f64>,
    now: Option<Timestamp>,
    settings: &Settings,
) -> SeriesReport {
    let built_in = exhaustion_limit(found.key.name());
    let limit = match (override_limit, built_in) {
        (Some(value), _) => Some(LimitReport {
            value,
            source: LimitSource::Option,
            heading: built_in.map(|known| known.heading),
        }),
        (None, Some(known)) => Some(LimitReport {
            value: known.limit,
            source: LimitSource::BuiltIn,
            heading: Some(known.heading),
        }),
        (None, None) => None,
    };
    let mut target = Target::new(limit.map(|limit| limit.value), plan.horizon)
        .heading(limit.and_then(|limit| limit.heading));
    if let Some(now) = now {
        target = target.at(now);
    }
    let history = now.and_then(|now| {
        select_history(&loaded.store, &found.key, now, plan.lookback, HistoryMode::Tiered)
    });
    let (answer, as_of) = match &history {
        Some(history) => {
            (forecast(history, &target, settings), history.points.last().map(|point| point.at))
        }
        None => (Answer::Unfitted(empty_history(settings)), None),
    };
    let detail = detail_of(&answer, found.unit.as_str());
    let mut entry = report::answered(&found.key, found.unit, limit, answer, detail, as_of);
    if let Some(history) = history {
        entry.detail = entry.detail.or_else(|| source_note(&history));
    }
    entry
}

fn source_note(history: &History) -> Option<String> {
    (history.source == Source::Raw && history.cut.is_some())
        .then(|| "the window stops at the last interruption of the series".to_owned())
}

fn empty_history(settings: &Settings) -> Unfitted {
    Unfitted::InsufficientHistory {
        shortage: Shortage {
            found_points: 0,
            found_span_seconds: 0.0,
            needed_points: settings.min_points,
            needed_span_seconds: settings.min_span.as_secs_f64(),
        },
    }
}

fn detail_of(answer: &Answer, unit: &str) -> Option<String> {
    match answer {
        Answer::Fitted(prediction) => view::explain_prediction(prediction, Some(unit)),
        Answer::Unfitted(unfitted) => Some(view::explain_unfitted(unfitted)),
    }
}

fn attach_agent_findings(
    plan: &Plan,
    report: &mut Report,
    err: &mut dyn Write,
) -> Result<(), CliError> {
    if plan.records.is_empty() {
        return Ok(());
    }
    let files: Vec<PathBuf> = plan.records.iter().flat_map(|path| record_files(path)).collect();
    if files.is_empty() {
        writeln!(err, "note: none of the records files exists")?;
        return Ok(());
    }
    let latest = latest_findings(&files, FORECAST_OBSERVER)?;
    for series in &mut report.series {
        let mut matching: Vec<&sysora_observers::Finding> = latest
            .findings
            .values()
            .filter(|finding| {
                finding.subject.metric == series.metric && finding.subject.labels == series.labels
            })
            .collect();
        matching.sort_by_key(|finding| finding.at);
        series.agent = matching.into_iter().map(AgentFinding::of).collect();
    }
    if latest.dropped > 0 {
        writeln!(
            err,
            "note: {} more forecast findings in the records were not read",
            latest.dropped
        )?;
    }
    if latest.findings.is_empty() {
        writeln!(err, "note: the records hold no finding of the forecast observer")?;
    }
    Ok(())
}
