import json
from collections.abc import Iterator, Mapping
from dataclasses import dataclass
from pathlib import Path
from types import TracebackType
from typing import IO, Any

TRACE_SCHEMA = 1


class TraceError(ValueError):
    pass


Labels = tuple[tuple[str, str], ...]


def labels_of(raw: Mapping[str, str]) -> Labels:
    return tuple(sorted(raw.items()))


@dataclass(frozen=True)
class TraceHeader:
    schema: int
    version: str
    boot_id: str
    started_at: int
    interval_ms: int
    resource: Mapping[str, str]


@dataclass(frozen=True)
class Series:
    id: int
    metric: str
    unit: str
    kind: str
    labels: Labels

    @property
    def is_counter(self) -> bool:
        return self.kind == "counter"

    def render(self) -> str:
        if not self.labels:
            return self.metric
        inner = ",".join(f'{key}="{value}"' for key, value in self.labels)
        return f"{self.metric}{{{inner}}}"


@dataclass(frozen=True)
class Interruption:
    metric: str
    labels: Labels
    reason: str


@dataclass(frozen=True)
class Tick:
    at: int
    values: Mapping[Series, float]
    interruptions: tuple[Interruption, ...] = ()


def _header(line: dict[str, Any]) -> TraceHeader:
    try:
        return TraceHeader(
            schema=int(line["schema"]),
            version=str(line["version"]),
            boot_id=str(line["boot_id"]),
            started_at=int(line["started_at"]),
            interval_ms=int(line["interval_ms"]),
            resource=dict(line["resource"]),
        )
    except (KeyError, TypeError, ValueError) as error:
        raise TraceError(f"the header is malformed: {error}") from error


def _series(line: dict[str, Any], number: int) -> Series:
    try:
        return Series(
            id=int(line["id"]),
            metric=str(line["metric"]),
            unit=str(line["unit"]),
            kind=str(line["kind"]),
            labels=labels_of(line["labels"]),
        )
    except (KeyError, TypeError, ValueError, AttributeError) as error:
        raise TraceError(f"line {number}: a series declaration is malformed: {error}") from error


class TraceReader:
    def __init__(self, stream: IO[str], *, owns_stream: bool = False) -> None:
        self._stream = stream
        self._owns_stream = owns_stream
        self._series: dict[int, Series] = {}
        self._line = 0
        self.truncated = False
        try:
            self.header = self._read_header()
        except TraceError:
            self.close()
            raise

    @classmethod
    def open(cls, path: Path) -> "TraceReader":
        return cls(path.open("r", encoding="utf-8"), owns_stream=True)

    def close(self) -> None:
        if self._owns_stream:
            self._stream.close()

    def __enter__(self) -> "TraceReader":
        return self

    def __exit__(
        self,
        kind: type[BaseException] | None,
        error: BaseException | None,
        traceback: TracebackType | None,
    ) -> None:
        self.close()

    def _read_header(self) -> TraceHeader:
        first = self._stream.readline()
        if not first:
            raise TraceError("the trace is empty")
        self._line = 1
        try:
            decoded = json.loads(first)
        except json.JSONDecodeError as error:
            raise TraceError(f"line 1 is not valid JSON: {error}") from error
        if not isinstance(decoded, dict) or decoded.get("trace") != "header":
            raise TraceError("the trace does not start with a header")
        header = _header(decoded)
        if header.schema != TRACE_SCHEMA:
            raise TraceError(
                f"the trace has schema {header.schema}, this reader supports {TRACE_SCHEMA}"
            )
        return header

    def __iter__(self) -> Iterator[Tick]:
        while True:
            text = self._stream.readline()
            if not text:
                return
            self._line += 1
            complete = text.endswith("\n")
            body = text.strip()
            if not body:
                continue
            try:
                line = json.loads(body)
            except json.JSONDecodeError as error:
                if not complete:
                    self.truncated = True
                    return
                raise TraceError(f"line {self._line} is not valid JSON: {error}") from error
            if not isinstance(line, dict):
                raise TraceError(f"line {self._line} is not an object")
            kind = line.get("trace")
            if kind == "header":
                raise TraceError(f"line {self._line} repeats the header")
            if kind == "series":
                declared = _series(line, self._line)
                self._series[declared.id] = declared
            elif kind == "tick":
                yield self._tick(line)
            else:
                raise TraceError(f"line {self._line} has the unknown kind {kind!r}")

    def _tick(self, line: dict[str, Any]) -> Tick:
        try:
            at = int(line["at"])
            raw_values = line["values"]
            raw_interruptions = line.get("interruptions", [])
        except (KeyError, TypeError, ValueError) as error:
            raise TraceError(f"line {self._line}: a tick is malformed: {error}") from error
        values: dict[Series, float] = {}
        for entry in raw_values:
            identifier, value = entry
            declared = self._series.get(identifier)
            if declared is None:
                raise TraceError(f"line {self._line} refers to the undeclared series {identifier}")
            values[declared] = float(value)
        interruptions = tuple(
            Interruption(item["metric"], labels_of(item["labels"]), str(item["reason"]))
            for item in raw_interruptions
        )
        return Tick(at=at, values=values, interruptions=interruptions)


@dataclass(frozen=True)
class Trace:
    header: TraceHeader
    ticks: tuple[Tick, ...]
    truncated: bool

    @property
    def start(self) -> int:
        return self.ticks[0].at if self.ticks else self.header.started_at

    @property
    def end(self) -> int:
        return self.ticks[-1].at if self.ticks else self.header.started_at

    @property
    def duration_ms(self) -> int:
        return self.end - self.start


def load_trace(path: Path) -> Trace:
    with TraceReader.open(path) as reader:
        ticks = tuple(reader)
        return Trace(header=reader.header, ticks=ticks, truncated=reader.truncated)
