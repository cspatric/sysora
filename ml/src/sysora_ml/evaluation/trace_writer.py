import json
from collections.abc import Iterator
from pathlib import Path

from .trace import TRACE_SCHEMA, Series, Trace


def _line(document: dict[str, object]) -> str:
    return json.dumps(document, separators=(",", ":"), ensure_ascii=False)


def trace_lines(trace: Trace) -> Iterator[str]:
    header = trace.header
    yield _line(
        {
            "trace": "header",
            "schema": TRACE_SCHEMA,
            "version": header.version,
            "boot_id": header.boot_id,
            "started_at": header.started_at,
            "interval_ms": header.interval_ms,
            "resource": dict(header.resource),
        }
    )
    declared: set[Series] = set()
    for tick in trace.ticks:
        for series in tick.values:
            if series not in declared:
                declared.add(series)
                yield _line(
                    {
                        "trace": "series",
                        "id": series.id,
                        "metric": series.metric,
                        "unit": series.unit,
                        "kind": series.kind,
                        "labels": dict(series.labels),
                    }
                )
        record: dict[str, object] = {
            "trace": "tick",
            "at": tick.at,
            "values": [[series.id, value] for series, value in tick.values.items()],
        }
        if tick.interruptions:
            record["interruptions"] = [
                {"metric": item.metric, "labels": dict(item.labels), "reason": item.reason}
                for item in tick.interruptions
            ]
        yield _line(record)


def write_trace(trace: Trace, path: Path) -> None:
    with path.open("w", encoding="utf-8", newline="\n") as stream:
        for line in trace_lines(trace):
            stream.write(line + "\n")
