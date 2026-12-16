import math
from collections.abc import Iterable, Mapping, Sequence
from dataclasses import dataclass
from typing import Protocol

from ..evaluation.trace import Tick
from ..training.windows import FeatureKey

QUANTILES = (0.1, 0.5, 0.9)
SPREAD_FLOOR = 1e-3
HALF_SCALE = 3.0
MIN_CONTEXT = 2


class TeacherError(ValueError):
    pass


class Forecaster(Protocol):
    def forecast(self, contexts: Sequence[Sequence[float]]) -> list[tuple[float, float, float]]: ...


@dataclass(frozen=True)
class Request:
    at: int
    feature: int
    context: tuple[float, ...]
    actual: float


def surprise(actual: float, low: float, median: float, high: float) -> float:
    spread = max(high - low, SPREAD_FLOOR * (abs(median) + 1.0))
    return abs(actual - median) / spread


def soft_target(score: float) -> float:
    squared = score * score
    return squared / (squared + HALF_SCALE * HALF_SCALE)


def requests(
    ticks: Iterable[Tick], features: Sequence[FeatureKey], *, context: int, interval_ms: int
) -> list[Request]:
    if context < MIN_CONTEXT:
        raise TeacherError("the teacher needs a context of at least two points")
    if not features:
        raise TeacherError("at least one feature is needed")
    positions = {key: index for index, key in enumerate(features)}
    histories: list[list[tuple[int, float]]] = [[] for _ in features]
    found: list[Request] = []
    for tick in ticks:
        for interruption in tick.interruptions:
            position = positions.get(FeatureKey(interruption.metric, interruption.labels))
            if position is not None:
                histories[position].clear()
        for series, value in tick.values.items():
            position = positions.get(FeatureKey(series.metric, series.labels))
            if position is None or not math.isfinite(value):
                continue
            history = histories[position]
            if history and (
                tick.at <= history[-1][0] or 2 * (tick.at - history[-1][0]) > 3 * interval_ms
            ):
                history.clear()
            if len(history) >= MIN_CONTEXT:
                past = tuple(point for _, point in history[-context:])
                found.append(Request(tick.at, position, past, value))
            history.append((tick.at, value))
            del history[: max(0, len(history) - context)]
    return found


def score_ticks(
    ticks: Sequence[Tick],
    features: Sequence[FeatureKey],
    forecaster: Forecaster,
    *,
    context: int,
    interval_ms: int,
    batch: int = 1024,
) -> dict[int, float]:
    pending = requests(ticks, features, context=context, interval_ms=interval_ms)
    worst: dict[int, float] = {}
    for start in range(0, len(pending), batch):
        part = pending[start : start + batch]
        quantiles = forecaster.forecast([request.context for request in part])
        if len(quantiles) != len(part):
            raise TeacherError("the forecaster returned a different number of forecasts")
        for request, (low, median, high) in zip(part, quantiles, strict=True):
            value = surprise(request.actual, low, median, high)
            if math.isfinite(value):
                worst[request.at] = max(worst.get(request.at, 0.0), value)
    return dict(sorted(worst.items()))


def targets(scores: Mapping[int, float]) -> dict[int, float]:
    return {at: soft_target(score) for at, score in scores.items()}
