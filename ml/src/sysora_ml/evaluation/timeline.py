import tomllib
from collections.abc import Mapping
from dataclasses import dataclass
from datetime import datetime
from pathlib import Path
from typing import Any

from .alerts import Alert

TIMELINE_SCHEMA = 1
MILLISECONDS = 1_000


class TimelineError(ValueError):
    pass


def _millis(value: object, name: str) -> int:
    if isinstance(value, bool):
        raise TimelineError(f"{name} must be a time")
    if isinstance(value, int):
        return value
    if isinstance(value, datetime):
        if value.tzinfo is None:
            raise TimelineError(f"{name} has no time zone, so it is ambiguous")
        return round(value.timestamp() * MILLISECONDS)
    raise TimelineError(f"{name} must be unix milliseconds or a time with a zone")


def _seconds(value: object, name: str) -> int:
    if isinstance(value, bool) or not isinstance(value, int | float) or value < 0:
        raise TimelineError(f"{name} must be a number of seconds that is not negative")
    return round(value * MILLISECONDS)


@dataclass(frozen=True)
class Fault:
    id: str
    mechanism: str
    onset: int
    end: int
    before_ms: int
    after_ms: int
    domains: frozenset[str]
    entities: tuple[str, ...]

    @property
    def window_start(self) -> int:
        return self.onset - self.before_ms

    @property
    def window_end(self) -> int:
        return self.end + self.after_ms

    def covers(self, at: int) -> bool:
        return self.window_start <= at <= self.window_end

    def admits(self, alert: Alert) -> bool:
        return self.covers(alert.at) and (not self.domains or alert.domain in self.domains)


@dataclass(frozen=True)
class Condition:
    id: str
    domains: frozenset[str]
    metrics: frozenset[str]
    start: int | None
    end: int | None
    labels: tuple[tuple[str, str], ...] = ()

    def matches(self, alert: Alert) -> bool:
        return (
            (not self.domains or alert.domain in self.domains)
            and (not self.metrics or alert.metric in self.metrics)
            and all(pair in alert.labels for pair in self.labels)
            and (self.start is None or alert.at >= self.start)
            and (self.end is None or alert.at <= self.end)
        )


@dataclass(frozen=True)
class Timeline:
    faults: tuple[Fault, ...]
    conditions: tuple[Condition, ...] = ()


def _fault(raw: Mapping[str, Any], defaults: Mapping[str, int | None]) -> Fault:
    identifier = raw.get("id")
    if not isinstance(identifier, str) or not identifier.strip():
        raise TimelineError("every fault needs a non-empty id")
    name = f"fault {identifier!r}"
    if "onset" not in raw or "end" not in raw:
        raise TimelineError(f"{name} needs an onset and an end")
    onset = _millis(raw["onset"], f"{name} onset")
    end = _millis(raw["end"], f"{name} end")
    if end < onset:
        raise TimelineError(f"{name} ends before it starts")
    tolerances: dict[str, int] = {}
    for key in ("before_seconds", "after_seconds"):
        if key in raw:
            tolerances[key] = _seconds(raw[key], f"{name} {key}")
        elif defaults[key] is not None:
            tolerances[key] = defaults[key] or 0
        else:
            raise TimelineError(f"{name} has no {key} and the file sets no default")
    domains = raw.get("domains", [])
    entities = raw.get("entities", [])
    if not isinstance(domains, list) or not all(isinstance(item, str) for item in domains):
        raise TimelineError(f"{name} domains must be a list of strings")
    if not isinstance(entities, list) or not all(isinstance(item, str) for item in entities):
        raise TimelineError(f"{name} entities must be a list of strings")
    return Fault(
        id=identifier,
        mechanism=str(raw.get("mechanism", "")),
        onset=onset,
        end=end,
        before_ms=tolerances["before_seconds"],
        after_ms=tolerances["after_seconds"],
        domains=frozenset(domains),
        entities=tuple(entities),
    )


def _strings(raw: Mapping[str, Any], key: str, name: str) -> frozenset[str]:
    values = raw.get(key, [])
    if not isinstance(values, list) or not all(isinstance(item, str) for item in values):
        raise TimelineError(f"{name} {key} must be a list of strings")
    return frozenset(values)


def _condition(raw: Mapping[str, Any]) -> Condition:
    identifier = raw.get("id")
    if not isinstance(identifier, str) or not identifier.strip():
        raise TimelineError("every condition needs a non-empty id")
    name = f"condition {identifier!r}"
    domains = _strings(raw, "domains", name)
    metrics = _strings(raw, "metrics", name)
    if not domains and not metrics:
        raise TimelineError(f"{name} must name a domain or a metric, or it would hide every alert")
    start = _millis(raw["start"], f"{name} start") if "start" in raw else None
    end = _millis(raw["end"], f"{name} end") if "end" in raw else None
    if start is not None and end is not None and end < start:
        raise TimelineError(f"{name} ends before it starts")
    labels = raw.get("labels", {})
    if not isinstance(labels, dict) or not all(
        isinstance(key, str) and isinstance(value, str) for key, value in labels.items()
    ):
        raise TimelineError(f"{name} labels must be a table of strings")
    return Condition(identifier, domains, metrics, start, end, tuple(sorted(labels.items())))


def parse_timeline(text: str) -> Timeline:
    try:
        document = tomllib.loads(text)
    except tomllib.TOMLDecodeError as error:
        raise TimelineError(f"the timeline is not valid TOML: {error}") from error
    if document.get("schema") != TIMELINE_SCHEMA:
        raise TimelineError(
            f"the timeline has schema {document.get('schema')!r}, "
            f"this reader supports {TIMELINE_SCHEMA}"
        )
    tolerance = document.get("tolerance", {})
    defaults: dict[str, int | None] = {"before_seconds": None, "after_seconds": None}
    for key in defaults:
        if key in tolerance:
            defaults[key] = _seconds(tolerance[key], f"tolerance {key}")
    faults = tuple(_fault(raw, defaults) for raw in document.get("fault", []))
    identifiers = [fault.id for fault in faults]
    if len(set(identifiers)) != len(identifiers):
        raise TimelineError("fault ids must be unique")
    conditions = tuple(_condition(raw) for raw in document.get("condition", []))
    names = [condition.id for condition in conditions]
    if len(set(names)) != len(names):
        raise TimelineError("condition ids must be unique")
    return Timeline(
        faults=tuple(sorted(faults, key=lambda fault: fault.onset)), conditions=conditions
    )


def read_timeline(path: Path) -> Timeline:
    return parse_timeline(path.read_text(encoding="utf-8"))
