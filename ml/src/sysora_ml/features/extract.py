import itertools
import math
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from typing import Any

from .spec import (
    CLIP,
    MAX_FEATURES,
    MAX_OUTPUT,
    FeatureDef,
    FeatureError,
    Scale,
    Shape,
    compile_def,
)

SECONDS_PER_DAY = 86_400.0
SECONDS_PER_WEEK = 604_800.0
THURSDAY_OFFSET_SECONDS = 3.0 * SECONDS_PER_DAY

Reading = Mapping[str, Any]


class NotReadyError(Exception):
    def __init__(self, feature: int, state: Mapping[str, Any]) -> None:
        super().__init__(f"feature {feature} is not ready: {dict(state)}")
        self.feature = feature
        self.state = dict(state)


@dataclass(frozen=True)
class Extraction:
    values: list[float]
    missing: list[tuple[int, dict[str, Any]]]


def ready(values: Sequence[float]) -> Reading:
    return {"state": "ready", "values": list(values)}


def insufficient(have: int, need: int) -> Reading:
    return {"state": "insufficient", "have": have, "need": need}


def unavailable() -> Reading:
    return {"state": "unavailable"}


def _apply(scale: Scale, raw: float) -> float:
    return max(-CLIP, min(CLIP, (raw - scale.mean) / scale.std))


def _slope(points: Sequence[float]) -> float:
    count = len(points)
    mean = math.fsum(points) / count
    centre = (count - 1) / 2
    covariance = math.fsum((index - centre) * (value - mean) for index, value in enumerate(points))
    spread = math.fsum((index - centre) ** 2 for index in range(count))
    return covariance / spread


def _std(points: Sequence[float]) -> float:
    mean = math.fsum(points) / len(points)
    return math.sqrt(math.fsum((value - mean) ** 2 for value in points) / len(points))


def _statistic(name: str, points: Sequence[float]) -> float:
    simple = {
        "last": lambda: points[-1],
        "change": lambda: points[-1] - points[0],
        "min": lambda: min(points),
        "max": lambda: max(points),
        "mean": lambda: math.fsum(points) / len(points),
        "std": lambda: _std(points),
        "slope": lambda: _slope(points),
    }
    return simple[name]()


def _cycle(period: str, seconds: float) -> list[float]:
    if period == "hour":
        fraction = (seconds % SECONDS_PER_DAY) / SECONDS_PER_DAY
    else:
        fraction = ((seconds + THURSDAY_OFFSET_SECONDS) % SECONDS_PER_WEEK) / SECONDS_PER_WEEK
    angle = 2 * math.pi * fraction
    return [math.sin(angle), math.cos(angle)]


def _compute(shape: Shape, reading: Reading, clock: float | None) -> list[float]:
    if shape.kind == "calendar":
        if clock is None or not math.isfinite(clock):
            raise _MissingError({"state": "no_clock"})
        return [value for period in shape.periods for value in _cycle(period, clock)]
    state = reading.get("state")
    if state == "insufficient":
        raise _MissingError(
            {"state": "insufficient", "have": reading["have"], "need": reading["need"]}
        )
    if state != "ready":
        raise _MissingError({"state": "unavailable"})
    values = list(reading["values"])
    need = shape.points_needed
    if len(values) < need:
        raise _MissingError({"state": "insufficient", "have": len(values), "need": need})
    points = values[len(values) - need :]
    if not all(math.isfinite(value) for value in points):
        raise _MissingError({"state": "non_finite"})
    if shape.kind == "window":
        return [_apply(shape.scale, value) for value in points]
    if shape.kind == "delta":
        return [_apply(shape.scale, b - a) for a, b in itertools.pairwise(points)]
    return [
        _apply(scale, _statistic(name, points))
        for name, scale in zip(shape.stats, shape.scales, strict=True)
    ]


class _MissingError(Exception):
    def __init__(self, state: dict[str, Any]) -> None:
        super().__init__(state["state"])
        self.state = state


class FeatureSet:
    def __init__(self, definitions: Sequence[FeatureDef]) -> None:
        if not definitions:
            raise FeatureError("the specification lists no features")
        if len(definitions) > MAX_FEATURES:
            raise FeatureError("the specification lists too many features")
        self.definitions = tuple(definitions)
        self.shapes = tuple(compile_def(item, index) for index, item in enumerate(definitions))
        self.output_len = sum(
            shape.width + (1 if item.optional else 0)
            for item, shape in zip(self.definitions, self.shapes, strict=True)
        )
        if self.output_len > MAX_OUTPUT:
            raise FeatureError("the specification produces too many values")

    def points_needed(self, index: int) -> int:
        return self.shapes[index].points_needed

    def extract(self, readings: Sequence[Reading], clock: float | None = None) -> Extraction:
        if len(readings) != len(self.definitions):
            raise FeatureError("the number of readings does not match the features")
        values: list[float] = []
        missing: list[tuple[int, dict[str, Any]]] = []
        for index, (item, shape, reading) in enumerate(
            zip(self.definitions, self.shapes, readings, strict=True)
        ):
            try:
                part = _compute(shape, reading, clock)
            except _MissingError as error:
                if not item.optional:
                    raise NotReadyError(index, error.state) from error
                values.extend([0.0] * shape.width)
                values.append(0.0)
                missing.append((index, error.state))
                continue
            values.extend(part)
            if item.optional:
                values.append(1.0)
        return Extraction(values, missing)
