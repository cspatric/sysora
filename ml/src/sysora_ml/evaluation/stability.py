import json
from collections.abc import Iterable, Iterator, Sequence
from dataclasses import dataclass
from pathlib import Path

from .alerts import RECORD_SCHEMA, Alert, AlertError
from .metrics import score_run
from .timeline import Condition, Fault
from .trace import labels_of

MILLISECONDS_PER_HOUR = 3_600_000
RAISED = "raised"
CLEARED = "cleared"
PHASES = frozenset({RAISED, "updated", CLEARED})


@dataclass(frozen=True)
class Event:
    alert: Alert
    phase: str


@dataclass(frozen=True)
class Flapping:
    opens: int
    reopens: int
    closes: int | None
    fault_free_ms: int

    @property
    def hours(self) -> float:
        return self.fault_free_ms / MILLISECONDS_PER_HOUR


def parse_events(lines: Iterable[str]) -> Iterator[Event]:
    for number, text in enumerate(lines, start=1):
        body = text.strip()
        if not body:
            continue
        try:
            record = json.loads(body)
        except json.JSONDecodeError as error:
            raise AlertError(f"line {number} is not valid JSON: {error}") from error
        if not isinstance(record, dict) or record.get("record") not in {"finding", "incident"}:
            raise AlertError(f"line {number} is not a Sysora record")
        if record.get("schema") != RECORD_SCHEMA:
            raise AlertError(
                f"line {number} has the record schema {record.get('schema')!r}, "
                f"this reader supports {RECORD_SCHEMA}"
            )
        if record["record"] != "finding":
            continue
        phase = record.get("phase")
        if phase not in PHASES:
            raise AlertError(f"line {number}: the finding has the unknown phase {phase!r}")
        try:
            alert = Alert(
                at=int(record["at"]),
                observer=str(record["observer"]),
                rule=str(record["rule"]),
                domain=str(record["domain"]),
                severity=str(record["severity"]),
                metric=str(record["metric"]),
                labels=labels_of(record["labels"]),
            )
        except (KeyError, TypeError, ValueError, AttributeError) as error:
            raise AlertError(f"line {number}: a finding is malformed: {error}") from error
        yield Event(alert, phase)


def read_events(path: Path) -> tuple[Event, ...]:
    with path.open("r", encoding="utf-8") as stream:
        return tuple(sorted(parse_events(stream), key=lambda event: event.alert.at))


def _key(alert: Alert) -> tuple[str, str, str, tuple[tuple[str, str], ...]]:
    return (alert.observer, alert.rule, alert.metric, alert.labels)


def flapping_of_events(
    span: tuple[int, int],
    faults: Sequence[Fault],
    events: Sequence[Event],
    conditions: Sequence[Condition] = (),
    *,
    closes_known: bool = True,
) -> Flapping:
    raised = [event.alert for event in events if event.phase == RAISED]
    fault_free = score_run(span, faults, raised, conditions).fault_free_ms
    opened: set[tuple[str, str, str, tuple[tuple[str, str], ...]]] = set()
    opens = reopens = closes = 0
    for event in sorted(events, key=lambda item: item.alert.at):
        alert = event.alert
        quiet = not any(fault.covers(alert.at) for fault in faults) and not any(
            condition.matches(alert) for condition in conditions
        )
        if event.phase == RAISED:
            seen = _key(alert) in opened
            opened.add(_key(alert))
            if quiet:
                opens += 1
                reopens += 1 if seen else 0
        elif event.phase == CLEARED and quiet:
            closes += 1
    return Flapping(opens, reopens, closes if closes_known else None, fault_free)


def flapping_of_alerts(
    span: tuple[int, int],
    faults: Sequence[Fault],
    alerts: Sequence[Alert],
    conditions: Sequence[Condition] = (),
) -> Flapping:
    events = [Event(alert, RAISED) for alert in alerts]
    return flapping_of_events(span, faults, events, conditions, closes_known=False)


def opens_per_hour(runs: Sequence[Flapping]) -> float | None:
    hours = sum(run.hours for run in runs)
    return sum(run.opens for run in runs) / hours if hours > 0 else None


def reopens_per_hour(runs: Sequence[Flapping]) -> float | None:
    hours = sum(run.hours for run in runs)
    return sum(run.reopens for run in runs) / hours if hours > 0 else None
