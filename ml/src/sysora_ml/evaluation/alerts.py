import json
from collections.abc import Iterable, Iterator
from dataclasses import dataclass
from pathlib import Path

from .trace import Labels, labels_of

RECORD_SCHEMA = 2
RAISED = "raised"
SHADOW = "shadow"
RECORD_KINDS = {"finding", "incident", SHADOW}


class AlertError(ValueError):
    pass


@dataclass(frozen=True)
class Alert:
    at: int
    observer: str
    rule: str
    domain: str
    severity: str
    metric: str
    labels: Labels

    def subject(self) -> str:
        if not self.labels:
            return self.metric
        inner = ",".join(f'{key}="{value}"' for key, value in self.labels)
        return f"{self.metric}{{{inner}}}"


def parse_alerts(lines: Iterable[str], *, include_shadow: bool = False) -> Iterator[Alert]:
    for number, text in enumerate(lines, start=1):
        body = text.strip()
        if not body:
            continue
        try:
            record = json.loads(body)
        except json.JSONDecodeError as error:
            raise AlertError(f"line {number} is not valid JSON: {error}") from error
        if not isinstance(record, dict) or record.get("record") not in RECORD_KINDS:
            raise AlertError(f"line {number} is not a Sysora record")
        if record.get("schema") != RECORD_SCHEMA:
            raise AlertError(
                f"line {number} has the record schema {record.get('schema')!r}, "
                f"this reader supports {RECORD_SCHEMA}"
            )
        counted = {"finding", SHADOW} if include_shadow else {"finding"}
        if record["record"] not in counted or record.get("phase") != RAISED:
            continue
        try:
            yield Alert(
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


def read_alerts(path: Path, *, include_shadow: bool = False) -> tuple[Alert, ...]:
    with path.open("r", encoding="utf-8") as stream:
        found = parse_alerts(stream, include_shadow=include_shadow)
        return tuple(sorted(found, key=lambda alert: alert.at))
