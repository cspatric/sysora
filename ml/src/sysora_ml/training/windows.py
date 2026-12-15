import math
from collections import deque
from collections.abc import Iterable, Iterator, Mapping, Sequence
from dataclasses import dataclass

from ..evaluation.trace import Labels, Series, Tick, labels_of

CLOCK_STEP_TOLERANCE_MS = 1_000
DEFAULT_CAPACITY = 360


class WindowError(ValueError):
    pass


@dataclass(frozen=True)
class FeatureKey:
    series: str
    labels: Labels = ()

    @classmethod
    def of(cls, series: str, labels: Mapping[str, str] | None = None) -> "FeatureKey":
        return cls(series, labels_of(labels or {}))

    def render(self) -> str:
        if not self.labels:
            return self.series
        inner = ",".join(f'{key}="{value}"' for key, value in self.labels)
        return f"{self.series}{{{inner}}}"


@dataclass(frozen=True)
class Observation:
    at: int
    windows: tuple[tuple[float, ...], ...]


class _History:
    def __init__(self, size: int) -> None:
        self._size = size
        self._points: deque[tuple[int, float]] = deque(maxlen=size)
        self._segment = 0

    def interrupt(self) -> None:
        self._segment = 0

    def push(self, at: int, value: float) -> None:
        if not math.isfinite(value):
            return
        if self._points:
            latest = self._points[-1][0]
            if at < latest:
                if latest - at <= CLOCK_STEP_TOLERANCE_MS:
                    return
                self._segment = 0
        self._points.append((at, value))
        self._segment = min(self._segment + 1, len(self._points))

    def window(self, now: int, interval_ms: int) -> tuple[float, ...] | None:
        if not self._points:
            return None
        latest = self._points[-1][0]
        if 2 * (now - latest) > 3 * interval_ms:
            return None
        if self._segment < self._size:
            return None
        return tuple(value for _, value in self._points)


def _positions(
    features: Sequence[FeatureKey], window: int, interval_ms: int, capacity: int
) -> dict[FeatureKey, int]:
    if window < 1:
        raise WindowError("the window must hold at least one point")
    if window > capacity:
        raise WindowError(
            f"a window of {window} points is longer than the {capacity} points "
            "that the agent keeps for each series, so the model could never run"
        )
    if interval_ms < 1:
        raise WindowError("the interval must be at least one millisecond")
    if not features:
        raise WindowError("at least one feature is needed")
    positions = {key: position for position, key in enumerate(features)}
    if len(positions) != len(features):
        raise WindowError("a feature is listed twice")
    return positions


def replay_windows(
    ticks: Iterable[Tick],
    features: Sequence[FeatureKey],
    *,
    window: int,
    interval_ms: int,
    capacity: int = DEFAULT_CAPACITY,
) -> Iterator[Observation]:
    positions = _positions(features, window, interval_ms, capacity)
    histories = [_History(window) for _ in features]
    known: dict[Series, int | None] = {}
    for tick in ticks:
        for interruption in tick.interruptions:
            position = positions.get(FeatureKey(interruption.metric, interruption.labels))
            if position is not None:
                histories[position].interrupt()
        for series, value in tick.values.items():
            if series not in known:
                known[series] = positions.get(FeatureKey(series.metric, series.labels))
            position = known[series]
            if position is not None:
                histories[position].push(tick.at, value)
        ready: list[tuple[float, ...]] = []
        for history in histories:
            values = history.window(tick.at, interval_ms)
            if values is None:
                break
            ready.append(values)
        else:
            yield Observation(tick.at, tuple(ready))
