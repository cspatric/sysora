from collections.abc import Collection, Iterator
from typing import NamedTuple

from .baselines import MINIMUM_SCALE
from .trace import Series, Trace

MILLISECONDS = 1_000
DEFAULT_EXCLUDED_METRICS = frozenset({"host.uptime_seconds"})


class Reading(NamedTuple):
    tick: int
    at: int
    series: Series
    value: float


def minimum_scale(series: Series) -> float:
    unit = f"{series.unit}_per_second" if series.is_counter else series.unit
    return MINIMUM_SCALE.get(unit, 0.0)


class ReadingStream:
    def __init__(
        self,
        trace: Trace,
        excluded_metrics: Collection[str] = DEFAULT_EXCLUDED_METRICS,
        excluded_prefixes: tuple[str, ...] = (),
    ) -> None:
        self._trace = trace
        self._metrics = excluded_metrics
        self._prefixes = excluded_prefixes
        self.excluded: set[Series] = set()
        self.seen: set[Series] = set()

    def __iter__(self) -> Iterator[Reading]:
        previous: dict[Series, tuple[int, float]] = {}
        for tick_number, tick in enumerate(self._trace.ticks):
            resets = {(item.metric, item.labels) for item in tick.interruptions}
            for series, raw in tick.values.items():
                if series in self.excluded:
                    continue
                if series.metric in self._metrics or series.metric.startswith(self._prefixes):
                    self.excluded.add(series)
                    continue
                self.seen.add(series)
                value = _measure(
                    previous, series, tick.at, raw, (series.metric, series.labels) in resets
                )
                if value is not None:
                    yield Reading(tick_number, tick.at, series, value)


def _measure(
    previous: dict[Series, tuple[int, float]],
    series: Series,
    at: int,
    value: float,
    reset: bool,
) -> float | None:
    if not series.is_counter:
        return value
    before = previous.get(series)
    previous[series] = (at, value)
    if reset or before is None:
        return None
    seconds = (at - before[0]) / MILLISECONDS
    if seconds <= 0 or value < before[1]:
        return None
    return (value - before[1]) / seconds
