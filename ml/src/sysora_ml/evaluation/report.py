import json
from collections.abc import Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from .alerts import Alert, read_alerts
from .baselines import RobustZ, detect
from .metrics import (
    DEFAULT_RESAMPLES,
    MINIMUM_RUNS,
    Estimate,
    EvaluationError,
    RunScore,
    Statistic,
    estimate,
    false_alarms_per_day,
    median_delay_seconds,
    paired_difference,
    precision,
    recall,
    score_run,
)
from .timeline import read_timeline
from .trace import load_trace

BASELINES = {"b1": "robust z-score"}


@dataclass(frozen=True)
class RunFiles:
    trace: Path
    timeline: Path
    alerts: Path | None = None
    include_shadow: bool = False


@dataclass(frozen=True)
class Report:
    detector: str
    runs: tuple[RunScore, ...]
    recall: Estimate
    precision: Estimate
    false_alarms_per_day: Estimate
    median_delay_seconds: Estimate
    truncated: tuple[str, ...]


def evaluate_run(files: RunFiles, baseline: str | None) -> tuple[RunScore, bool]:
    trace = load_trace(files.trace)
    timeline = read_timeline(files.timeline)
    alerts: Sequence[Alert]
    if baseline is None:
        if files.alerts is None:
            raise EvaluationError(f"{files.trace} has no alerts and no baseline was chosen")
        alerts = read_alerts(files.alerts, include_shadow=files.include_shadow)
    elif baseline in BASELINES:
        if files.alerts is not None:
            raise EvaluationError("a baseline makes its own alerts, so give no alert file")
        alerts = detect(trace, RobustZ()).alerts
    else:
        raise EvaluationError(f"unknown baseline {baseline!r}")
    score = score_run((trace.start, trace.end), timeline.faults, alerts, timeline.conditions)
    return score, trace.truncated


def build_report(
    detector: str,
    runs: Sequence[RunScore],
    truncated: Sequence[str] = (),
    *,
    resamples: int = DEFAULT_RESAMPLES,
    seed: int = 0,
) -> Report:
    def measure(statistic: Statistic, missing: str) -> Estimate:
        return estimate(runs, statistic, resamples=resamples, seed=seed, missing=missing)

    return Report(
        detector=detector,
        runs=tuple(runs),
        recall=measure(recall, "the timelines have no faults"),
        precision=measure(precision, "the detector raised no alerts"),
        false_alarms_per_day=measure(false_alarms_per_day, "the faults cover the whole trace"),
        median_delay_seconds=measure(median_delay_seconds, "no fault was detected"),
        truncated=tuple(truncated),
    )


def _estimate_json(value: Estimate) -> dict[str, Any]:
    interval = None
    if value.interval is not None:
        interval = {
            "low": value.interval.low,
            "high": value.interval.high,
            "level": value.interval.level,
            "resamples": value.interval.resamples,
        }
    return {"value": value.value, "interval": interval, "reason": value.reason}


def _document(report: Report) -> dict[str, Any]:
    totals = {
        "runs": len(report.runs),
        "faults": sum(run.faults for run in report.runs),
        "detected": sum(run.detected for run in report.runs),
        "alerts": sum(run.alerts for run in report.runs),
        "relevant": sum(run.relevant for run in report.runs),
        "unattributed": sum(run.unattributed for run in report.runs),
        "spurious": sum(run.spurious for run in report.runs),
        "known": sum(run.known for run in report.runs),
        "fault_free_days": sum(run.fault_free_days for run in report.runs),
    }
    return {
        "detector": report.detector,
        "totals": totals,
        "recall": _estimate_json(report.recall),
        "precision": _estimate_json(report.precision),
        "false_alarms_per_day": _estimate_json(report.false_alarms_per_day),
        "median_delay_seconds": _estimate_json(report.median_delay_seconds),
        "truncated": list(report.truncated),
    }


def to_json(report: Report) -> str:
    return json.dumps(_document(report), indent=2, sort_keys=True)


def _cell(value: Estimate, digits: int, unit: str = "") -> str:
    if value.value is None:
        return f"unavailable ({value.reason})"
    text = f"{value.value:.{digits}f}{unit}"
    if value.interval is not None:
        low, high = value.interval.low, value.interval.high
        level = round(value.interval.level * 100)
        return f"{text}  [{low:.{digits}f}{unit}, {high:.{digits}f}{unit}] at {level}%"
    return f"{text}  (no interval: {value.reason})"


def render_text(report: Report) -> str:
    runs = report.runs
    lines = [
        f"detector              {report.detector}",
        f"runs                  {len(runs)}",
        f"faults                {sum(run.detected for run in runs)} detected "
        f"of {sum(run.faults for run in runs)}",
        f"alerts                {sum(run.alerts for run in runs)} "
        f"({sum(run.relevant for run in runs)} relevant, "
        f"{sum(run.unattributed for run in runs)} unattributed, "
        f"{sum(run.spurious for run in runs)} outside every window; "
        f"{sum(run.known for run in runs)} more ignored as known conditions)",
        f"fault-free time       {sum(run.fault_free_days for run in runs):.3f} days",
        f"recall                {_cell(report.recall, 3)}",
        f"precision             {_cell(report.precision, 3)}",
        f"false alarms per day  {_cell(report.false_alarms_per_day, 2)}",
        f"median delay          {_cell(report.median_delay_seconds, 1, ' s')}",
    ]
    lines.extend(f"truncated trace       {name}" for name in report.truncated)
    return "\n".join(lines) + "\n"


COMPARED: tuple[tuple[str, Statistic, int, str, str], ...] = (
    ("recall", recall, 3, "", "the timelines have no faults"),
    ("precision", precision, 3, "", "a detector raised no alerts"),
    ("false alarms per day", false_alarms_per_day, 2, "", "the faults cover the whole trace"),
    ("median delay", median_delay_seconds, 1, " s", "a detector detected no fault"),
)


@dataclass(frozen=True)
class Comparison:
    first: Report
    second: Report
    differences: tuple[tuple[str, Estimate, int, str], ...]


def _difference(
    first: Sequence[RunScore],
    second: Sequence[RunScore],
    statistic: Statistic,
    missing: str,
    resamples: int,
    seed: int,
) -> Estimate:
    left = statistic(first)
    right = statistic(second)
    if left is None or right is None:
        return Estimate(None, None, missing)
    interval = paired_difference(first, second, statistic, resamples=resamples, seed=seed)
    if interval is None:
        reason = f"an interval needs at least {MINIMUM_RUNS} runs and there are {len(first)}"
        return Estimate(left - right, None, reason)
    return Estimate(left - right, interval, None)


def compare_reports(
    first: Report,
    second: Report,
    *,
    resamples: int = DEFAULT_RESAMPLES,
    seed: int = 0,
) -> Comparison:
    if len(first.runs) != len(second.runs):
        raise EvaluationError("a comparison needs the same runs for both detectors")
    differences = tuple(
        (
            name,
            _difference(first.runs, second.runs, statistic, missing, resamples, seed),
            digits,
            unit,
        )
        for name, statistic, digits, unit, missing in COMPARED
    )
    return Comparison(first=first, second=second, differences=differences)


def render_comparison(comparison: Comparison) -> str:
    lines = [render_text(comparison.first), render_text(comparison.second)]
    lines.append(
        f"difference, {comparison.first.detector} minus {comparison.second.detector}, "
        "paired by run\n"
    )
    for name, value, digits, unit in comparison.differences:
        lines.append(f"{name:<22}{_cell(value, digits, unit)}\n")
    return "\n".join(lines)


def comparison_json(comparison: Comparison) -> str:
    document = {
        "first": _document(comparison.first),
        "second": _document(comparison.second),
        "differences": {
            name.replace(" ", "_"): _estimate_json(value)
            for name, value, _, _ in comparison.differences
        },
    }
    return json.dumps(document, indent=2, sort_keys=True)
