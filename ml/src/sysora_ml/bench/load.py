import json
from collections.abc import Sequence
from dataclasses import dataclass, field
from time import perf_counter

from ..evaluation.alerts import Alert, AlertError
from ..evaluation.detectors import Detector
from ..evaluation.metrics import RunScore, score_run
from ..evaluation.scores import ScoreTable
from ..evaluation.stability import (
    Event,
    Flapping,
    flapping_of_alerts,
    flapping_of_events,
    read_events,
)
from ..evaluation.timeline import Timeline, TimelineError, read_timeline
from ..evaluation.trace import Trace, TraceError, load_trace
from .errors import BenchError
from .runs import RunDir

VITALS = (
    "agent.cpu_percent",
    "agent.memory_rss_bytes",
    "agent.threads",
    "agent.open_files",
    "agent.tick_duration_seconds",
)


@dataclass
class Loaded:
    run: RunDir
    trace: Trace
    timeline: Timeline
    events: tuple[Event, ...] | None
    vitals: dict[str, list[float]] = field(default_factory=dict)

    @property
    def span(self) -> tuple[int, int]:
        return (self.trace.start, self.trace.end)

    @property
    def hours(self) -> float:
        return self.trace.duration_ms / 3_600_000


@dataclass(frozen=True)
class Evidence:
    alerts: tuple[Alert, ...]
    score: RunScore
    flapping: Flapping
    table: ScoreTable | None = None
    seconds: float | None = None


def load_run(run: RunDir) -> Loaded:
    try:
        trace = load_trace(run.trace)
        timeline = read_timeline(run.timeline)
        events = read_events(run.alerts) if run.alerts.is_file() else None
    except (TraceError, TimelineError, AlertError, OSError, json.JSONDecodeError) as error:
        raise BenchError(f"run {run.name}: {error}") from error
    vitals: dict[str, list[float]] = {}
    for tick in trace.ticks:
        for series, value in tick.values.items():
            if series.metric in VITALS:
                vitals.setdefault(series.metric, []).append(value)
    return Loaded(run, trace, timeline, events, vitals)


def evidence_of_alerts(
    loaded: Loaded,
    alerts: Sequence[Alert],
    table: ScoreTable | None = None,
    seconds: float | None = None,
    span: tuple[int, int] | None = None,
) -> Evidence:
    span = span or loaded.span
    faults = loaded.timeline.faults
    conditions = loaded.timeline.conditions
    score = score_run(span, faults, alerts, conditions)
    flapping = flapping_of_alerts(span, faults, alerts, conditions)
    return Evidence(tuple(alerts), score, flapping, table, seconds)


def evidence_of_events(loaded: Loaded, events: tuple[Event, ...]) -> Evidence:
    faults = loaded.timeline.faults
    conditions = loaded.timeline.conditions
    raised = tuple(event.alert for event in events if event.phase == "raised")
    score = score_run(loaded.span, faults, raised, conditions)
    flapping = flapping_of_events(loaded.span, faults, events, conditions)
    return Evidence(raised, score, flapping)


def evidence_of_detector(loaded: Loaded, detector: Detector, *, timing: bool) -> Evidence:
    started = perf_counter()
    table = detector.table(loaded.trace) if detector.table is not None else None
    alerts = table.alerts() if table is not None else detector.alerts(loaded.trace, loaded.timeline)
    seconds = perf_counter() - started if timing else None
    return evidence_of_alerts(loaded, alerts, table, seconds)
