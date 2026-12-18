from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field
from typing import Protocol

from ..privacy import CREDENTIAL, EMAIL, HOME_PATH, IP_ADDRESS, PRIVATE_KEY, redact_text
from .parse import parse_record
from .record import DEFAULT_LIMITS, JsonValue, Limits, RecordError, Trajectory
from .writer import to_document

DEFAULT_MAX_SCAN = 65_536
MINIMUM_MAX_SCAN = 256
TRUNCATION_MARKER = "[TRUNCATED]"


class RedactionError(ValueError):
    pass


class Redactor(Protocol):
    @property
    def kind(self) -> str: ...

    def redact(self, text: str) -> tuple[str, int]: ...


@dataclass(frozen=True)
class PatternRedactor:
    kind: str

    def redact(self, text: str) -> tuple[str, int]:
        redacted, counts = redact_text(text, (self.kind,))
        return redacted, counts.get(self.kind, 0)


def builtin_redactors() -> tuple[Redactor, ...]:
    return tuple(
        PatternRedactor(kind) for kind in (PRIVATE_KEY, CREDENTIAL, EMAIL, IP_ADDRESS, HOME_PATH)
    )


@dataclass
class RedactionReport:
    records: int = 0
    records_changed: int = 0
    truncated_fields: int = 0
    replacements: dict[str, int] = field(default_factory=dict)

    def add(self, counts: Mapping[str, int], truncated: int) -> None:
        self.records += 1
        self.truncated_fields += truncated
        if counts or truncated:
            self.records_changed += 1
        for kind, count in counts.items():
            self.replacements[kind] = self.replacements.get(kind, 0) + count

    @property
    def total(self) -> int:
        return sum(self.replacements.values())


class _Walk:
    def __init__(self, redactors: Sequence[Redactor], max_scan: int) -> None:
        self.redactors = redactors
        self.max_scan = max_scan
        self.counts: dict[str, int] = {}
        self.truncated = 0

    def text(self, value: str) -> str:
        if len(value) > self.max_scan:
            value = value[: self.max_scan] + TRUNCATION_MARKER
            self.truncated += 1
        for redactor in self.redactors:
            value, found = redactor.redact(value)
            if found:
                self.counts[redactor.kind] = self.counts.get(redactor.kind, 0) + found
        return value

    def value(self, item: JsonValue, *, keys: bool = False) -> JsonValue:
        if isinstance(item, str):
            return self.text(item)
        if isinstance(item, list):
            return [self.value(entry, keys=keys) for entry in item]
        if isinstance(item, dict):
            found: dict[str, JsonValue] = {}
            for key, entry in item.items():
                base = self.text(key) if keys else key
                name, suffix = base, 2
                while name in found:
                    name = f"{base}#{suffix}"
                    suffix += 1
                found[name] = self.value(entry, keys=keys)
            return found
        return item

    def event(self, item: dict[str, JsonValue]) -> dict[str, JsonValue]:
        calls = item.get("type") == "tool_call"
        return {
            key: self.value(entry, keys=calls and key == "arguments") for key, entry in item.items()
        }


def redact_record(
    record: Trajectory,
    redactors: Sequence[Redactor] | None = None,
    *,
    max_scan: int = DEFAULT_MAX_SCAN,
    limits: Limits = DEFAULT_LIMITS,
) -> tuple[Trajectory, dict[str, int], int]:
    if max_scan < MINIMUM_MAX_SCAN:
        raise ValueError(f"max_scan must be at least {MINIMUM_MAX_SCAN}")
    walk = _Walk(builtin_redactors() if redactors is None else redactors, max_scan)
    document = to_document(record)
    previous = document.pop("redaction")["replacements"]
    events = [walk.event(event) for event in document.pop("events")]
    document = {key: walk.value(entry) for key, entry in document.items()}
    document["events"] = events
    merged = dict(previous)
    for kind, count in walk.counts.items():
        merged[kind] = merged.get(kind, 0) + count
    document["redaction"] = {"applied": True, "replacements": dict(sorted(merged.items()))}
    try:
        clean = parse_record(document, limits)
    except RecordError as error:
        raise RedactionError(
            f"trajectory {record.id!r} is not valid after redaction: {error.reason}"
        ) from error
    return clean, walk.counts, walk.truncated
