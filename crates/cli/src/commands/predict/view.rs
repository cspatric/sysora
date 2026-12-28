use std::io::{self, Write};
use std::time::Duration;

use sysora_observers::trend::{
    Confidence, NoTrend, NotExhausting, Prediction, Reach, Seasonality, Unfitted, Verdict,
};
use sysora_telemetry::GapReason;

use super::report::{Report, SeriesReport};
use crate::render::{self, Table};

const MAX_DISPLAYED_SECONDS: f64 = 3_153_600_000.0;

pub(super) fn span(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "-".to_owned();
    }
    render::duration(Duration::from_secs_f64(seconds.min(MAX_DISPLAYED_SECONDS)))
}

fn value(unit: Option<&str>, number: f64) -> String {
    match unit {
        Some("bytes") => render::bytes(number),
        Some("percent") => format!("{number:.1}%"),
        _ => render::number(number),
    }
}

const fn decimals(magnitude: f64) -> usize {
    if magnitude >= 10.0 {
        0
    } else if magnitude >= 1.0 {
        1
    } else if magnitude >= 0.1 {
        2
    } else if magnitude >= 0.01 {
        3
    } else if magnitude >= 0.001 {
        4
    } else if magnitude >= 0.000_1 {
        5
    } else {
        6
    }
}

fn two_digits(number: f64) -> String {
    if !number.is_finite() {
        return number.to_string();
    }
    let digits = decimals(number.abs());
    let text = format!("{number:.digits$}");
    let shown = if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.')
    } else {
        text.as_str()
    };
    if shown == "-0" { "0".to_owned() } else { shown.to_owned() }
}

fn per_hour(unit: Option<&str>, per_second: f64) -> String {
    let hourly = per_second * 3_600.0;
    let shown = match unit {
        Some("bytes") if hourly.abs() < 0.5 => render::bytes(0.0),
        Some("bytes") => render::bytes(hourly),
        Some("percent") => format!("{}%", two_digits(hourly)),
        _ => two_digits(hourly),
    };
    format!("{shown} per hour")
}

fn points(count: usize) -> String {
    let digits = count.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

fn range(prediction: &Prediction) -> Option<(f64, f64, Option<f64>)> {
    match prediction.verdict {
        Verdict::Exhausting { time, .. } | Verdict::NotExhausting { time: Some(time), .. } => {
            Some((time.median_seconds, time.earliest_seconds, time.latest_seconds))
        }
        _ => None,
    }
}

fn range_text(earliest: f64, latest: Option<f64>) -> String {
    match latest {
        Some(latest) => format!("{} to {}", span(earliest), span(latest)),
        None => format!("{} or later", span(earliest)),
    }
}

fn basis(prediction: &Prediction) -> String {
    let window = &prediction.window;
    let source = if window.resolution_seconds == 0 {
        "raw samples".to_owned()
    } else {
        format!("{} tier", span(f64::from(window.resolution_seconds)))
    };
    format!(
        "{} over {} ({} points, {source})",
        prediction.model.as_str(),
        span(window.span_seconds),
        points(window.points)
    )
}

fn confidence(prediction: &Prediction) -> String {
    let Some(assurance) = &prediction.assurance else { return "-".to_owned() };
    let mut text = assurance.confidence.as_str().to_owned();
    for downgrade in &assurance.downgrades {
        text.push_str(match downgrade {
            sysora_observers::trend::Downgrade::Accelerating => ", accelerating",
            sysora_observers::trend::Downgrade::LevelMisfit => ", level off the line",
            sysora_observers::trend::Downgrade::FarExtrapolation => {
                ", far beyond the window that was fitted"
            }
        });
    }
    if assurance.confidence == Confidence::Low && assurance.downgrades.is_empty() {
        text.push_str(", wide range");
    }
    text
}

pub(super) fn explain_unfitted(unfitted: &Unfitted) -> String {
    match unfitted {
        Unfitted::InsufficientHistory { shortage } => format!(
            "found {} points over {}, needs at least {} points over {}",
            points(shortage.found_points),
            span(shortage.found_span_seconds),
            points(shortage.needed_points),
            span(shortage.needed_span_seconds)
        ),
        Unfitted::SeriesReset { at, reason, shortage } => format!(
            "the series was interrupted at {} ({}), {} points over {} follow, needs at least {} points over {}",
            render::utc(*at),
            match reason {
                GapReason::CounterReset => "counter reset",
                GapReason::ClockStep => "clock step",
            },
            points(shortage.found_points),
            span(shortage.found_span_seconds),
            points(shortage.needed_points),
            span(shortage.needed_span_seconds)
        ),
        Unfitted::GapTooLarge { at, gap_seconds, allowed_seconds, shortage } => {
            let enough = shortage.found_points >= shortage.needed_points
                && shortage.found_span_seconds >= shortage.needed_span_seconds;
            if enough {
                format!(
                    "the newest sample, at {}, is {} before the end of the history, more than the {} allowed between samples",
                    render::utc(*at),
                    span(*gap_seconds),
                    span(*allowed_seconds)
                )
            } else {
                format!(
                    "a gap of {} at {} is more than the {} allowed between samples, {} points over {} follow it, needs at least {} points over {}",
                    span(*gap_seconds),
                    render::utc(*at),
                    span(*allowed_seconds),
                    points(shortage.found_points),
                    span(shortage.found_span_seconds),
                    points(shortage.needed_points),
                    span(shortage.needed_span_seconds)
                )
            }
        }
        Unfitted::NotFinite => "a value in the history is not a finite number".to_owned(),
    }
}

pub(super) fn explain_prediction(prediction: &Prediction, unit: Option<&str>) -> Option<String> {
    let timing = range(prediction).map(|(median, earliest, latest)| {
        format!(
            "reaches the limit in about {}, range {}",
            span(median),
            range_text(earliest, latest)
        )
    });
    match prediction.verdict {
        Verdict::Exhausting { .. } => None,
        Verdict::NotExhausting { why: NotExhausting::MovingAway, .. } => {
            Some("the series is moving away from the limit".to_owned())
        }
        Verdict::NotExhausting { why: NotExhausting::Saturating { asymptote }, .. } => {
            Some(format!(
                "the series is levelling off at about {}, short of the limit",
                value(unit, asymptote)
            ))
        }
        Verdict::NotExhausting { why: NotExhausting::BeyondHorizon, .. } => {
            timing.map(|timing| format!("{timing}, which is after the horizon"))
        }
        Verdict::NoTrend { reason: NoTrend::Constant } => {
            Some("the series is constant over the window".to_owned())
        }
        Verdict::NoTrend { reason: NoTrend::SlopeIncludesZero } => Some(format!(
            "the slope is between {} and {}, a range that includes zero, so there is no trend to extrapolate",
            per_hour(unit, prediction.slope.low),
            per_hour(unit, prediction.slope.high)
        )),
        Verdict::LimitReached { by } => {
            Some(format!("the series is already {} past the limit", value(unit, by)))
        }
        Verdict::LimitUnknown => Some(format!(
            "no limit is known for this metric, pass --limit, the slope is {} ({} to {})",
            per_hour(unit, prediction.slope.per_second),
            per_hour(unit, prediction.slope.low),
            per_hour(unit, prediction.slope.high)
        )),
    }
}

fn state_text(series: &SeriesReport) -> String {
    match series.prediction.as_ref().map(|prediction| prediction.verdict) {
        Some(Verdict::Exhausting { reach: Reach::Possible, .. }) => {
            "forecast (possible)".to_owned()
        }
        _ => series.state.to_owned(),
    }
}

fn seasonal_note(prediction: &Prediction, unit: Option<&str>) -> Option<String> {
    match prediction.seasonality {
        Seasonality::Applied { amplitude, noise_ratio, .. } => Some(format!(
            "a daily pattern of {} swing was removed, the residual noise fell to {:.0}% of what it was",
            value(unit, amplitude),
            noise_ratio * 100.0
        )),
        _ => None,
    }
}

fn row(series: &SeriesReport) -> Vec<String> {
    let unit = series.unit;
    let limit = series.limit.map_or_else(|| "-".to_owned(), |limit| value(unit, limit.value));
    let Some(prediction) = &series.prediction else {
        return vec![
            series.series.clone(),
            state_text(series),
            "-".to_owned(),
            limit,
            "-".to_owned(),
            "-".to_owned(),
            "-".to_owned(),
            "-".to_owned(),
        ];
    };
    let timing = range(prediction);
    vec![
        series.series.clone(),
        state_text(series),
        value(unit, prediction.level),
        limit,
        timing.map_or_else(|| "-".to_owned(), |(median, _, _)| span(median)),
        timing.map_or_else(|| "-".to_owned(), |(_, earliest, latest)| range_text(earliest, latest)),
        confidence(prediction),
        basis(prediction),
    ]
}

fn history_line(report: &Report) -> String {
    let history = &report.history;
    let files = match history.files {
        1 => "1 file".to_owned(),
        count => format!("{count} files"),
    };
    let span_text = match (history.from, history.to) {
        (Some(from), Some(to)) => format!("{} to {}", render::utc(from), render::utc(to)),
        _ => "no rounds".to_owned(),
    };
    let every = history
        .interval_seconds
        .map_or_else(String::new, |seconds| format!(", sampled every {}", span(seconds)));
    let cut = if history.truncated { ", the last line was cut short and ignored" } else { "" };
    format!("{files}, {} rounds, {span_text}{every}{cut}", points_u64(history.rounds))
}

fn points_u64(count: u64) -> String {
    points(usize::try_from(count).unwrap_or(usize::MAX))
}

pub(super) fn write(out: &mut dyn Write, report: &Report) -> io::Result<()> {
    writeln!(out, "history   {}", history_line(report))?;
    writeln!(
        out,
        "forecast  up to {} ahead of the end of the history, fitting the last {}, method {}",
        span(f64::from(u32::try_from(report.horizon_seconds).unwrap_or(u32::MAX))),
        span(f64::from(u32::try_from(report.lookback_seconds).unwrap_or(u32::MAX))),
        report.method
    )?;
    writeln!(out)?;
    if report.series.is_empty() {
        writeln!(out, "no series")?;
    } else {
        let mut table = Table::new(&[
            "SERIES",
            "STATE",
            "NOW",
            "LIMIT",
            "TIME TO LIMIT",
            "RANGE",
            "CONFIDENCE",
            "BASIS",
        ]);
        for series in &report.series {
            table.row(row(series));
        }
        table.write(out, 0)?;
    }
    write_why(out, report)?;
    write_agent(out, report)?;
    for note in &report.notes {
        writeln!(out, "note: {note}")?;
    }
    writeln!(out)?;
    writeln!(
        out,
        "{} of {} series forecast to reach their limit within the horizon",
        report.exhausting_within_horizon,
        report.series.len()
    )
}

fn write_why(out: &mut dyn Write, report: &Report) -> io::Result<()> {
    let mut opened = false;
    for series in &report.series {
        let mut lines: Vec<String> = Vec::new();
        if let Some(prediction) = &series.prediction {
            if matches!(prediction.verdict, Verdict::Exhausting { reach: Reach::Possible, .. }) {
                if let Some((median, earliest, _)) = range(prediction) {
                    lines.push(format!(
                        "the median, {}, is after the horizon but the earliest end of the range, {}, is inside it",
                        span(median),
                        span(earliest)
                    ));
                }
            } else if let Some(text) = explain_prediction(prediction, series.unit) {
                lines.push(text);
            }
            if let Some(note) = seasonal_note(prediction, series.unit) {
                lines.push(note);
            }
        } else if let Some(detail) = &series.detail {
            lines.push(detail.clone());
        }
        for line in lines {
            if !opened {
                writeln!(out, "\nwhy")?;
                opened = true;
            }
            writeln!(out, "  {}: {line}", series.series)?;
        }
    }
    Ok(())
}

fn write_agent(out: &mut dyn Write, report: &Report) -> io::Result<()> {
    let mut opened = false;
    for series in &report.series {
        for finding in &series.agent {
            if !opened {
                writeln!(out, "\nwhat the agent said, from the records")?;
                opened = true;
            }
            writeln!(
                out,
                "  {}: {} {} {} at {}: {}",
                series.series,
                finding.rule,
                finding.phase,
                finding.severity,
                render::utc(finding.at),
                finding.summary
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{per_hour, points, span, value};

    #[test]
    fn a_rate_per_second_is_shown_per_hour() {
        assert_eq!(per_hour(Some("percent"), 0.01), "36% per hour");
        assert_eq!(per_hour(Some("percent"), -0.01), "-36% per hour");
        assert_eq!(per_hour(Some("bytes"), 1_048_576.0 / 3_600.0), "1.0 MiB per hour");
        assert_eq!(per_hour(Some("count"), 2.0 / 3_600.0), "2 per hour");
    }

    #[test]
    fn a_slope_too_small_to_show_is_never_a_negative_zero() {
        assert_eq!(per_hour(Some("percent"), -1e-10), "0% per hour");
        assert_eq!(per_hour(Some("percent"), 0.0), "0% per hour");
        assert_eq!(per_hour(Some("bytes"), -0.000_1), "0 B per hour");
        assert_eq!(per_hour(Some("percent"), -0.000_000_2), "-0.00072% per hour");
        assert_eq!(per_hour(Some("percent"), 0.000_05), "0.18% per hour");
        assert_eq!(per_hour(Some("percent"), 0.001_25), "4.5% per hour");
        assert_eq!(per_hour(None, f64::NAN), "NaN per hour");
    }

    #[test]
    fn durations_that_cannot_be_shown_are_a_dash() {
        assert_eq!(span(f64::NAN), "-");
        assert_eq!(span(-1.0), "-");
        assert_eq!(span(f64::INFINITY), "-");
        assert_eq!(span(3_600.0), "1h");
        assert_ne!(span(1e30), "");
    }

    #[test]
    fn values_follow_the_unit_of_the_metric() {
        assert_eq!(value(Some("bytes"), 1_073_741_824.0), "1.0 GiB");
        assert_eq!(value(Some("percent"), 91.25), "91.2%");
        assert_eq!(value(Some("count"), 12.0), "12");
        assert_eq!(value(None, 0.5), "0.5");
    }

    #[test]
    fn point_counts_are_grouped_by_thousands() {
        assert_eq!(points(7), "7");
        assert_eq!(points(1_440), "1,440");
        assert_eq!(points(1_234_567), "1,234,567");
    }
}
