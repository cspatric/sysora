from collections.abc import Iterator
from dataclasses import dataclass
from pathlib import Path
from typing import BinaryIO

from ..jsonlines import JsonLineError, bounded_lines, strict_loads
from .parse import parse_record
from .record import DEFAULT_LIMITS, Limits, RecordError, Trajectory


@dataclass(frozen=True)
class Parsed:
    line: int
    record: Trajectory


@dataclass(frozen=True)
class Rejected:
    line: int
    error: RecordError


def decode_line(data: bytes, limits: Limits, line: int) -> Trajectory:
    try:
        document = strict_loads(data)
    except JsonLineError as error:
        raise RecordError(line, str(error)) from error
    return parse_record(document, limits, line)


def scan_stream(stream: BinaryIO, limits: Limits = DEFAULT_LIMITS) -> Iterator[Parsed | Rejected]:
    seen: set[str] = set()
    for number, data in bounded_lines(stream, limits.max_line_bytes):
        if data is None:
            message = f"is longer than {limits.max_line_bytes} bytes"
            yield Rejected(number, RecordError(number, message))
            continue
        try:
            record = decode_line(data, limits, number)
        except RecordError as error:
            yield Rejected(number, error)
            continue
        if record.id in seen:
            yield Rejected(number, RecordError(number, f"repeats the trajectory id {record.id!r}"))
            continue
        seen.add(record.id)
        yield Parsed(number, record)


def scan_file(path: Path, limits: Limits = DEFAULT_LIMITS) -> Iterator[Parsed | Rejected]:
    with path.open("rb") as stream:
        yield from scan_stream(stream, limits)


def read_records(path: Path, limits: Limits = DEFAULT_LIMITS) -> list[Trajectory]:
    records: list[Trajectory] = []
    for item in scan_file(path, limits):
        if isinstance(item, Rejected):
            raise item.error
        if len(records) >= limits.max_records:
            raise RecordError(item.line, f"is past the limit of {limits.max_records} records")
        records.append(item.record)
    return records
