import random
from collections.abc import Callable, Sequence
from typing import TypeVar

from .metrics import (
    DEFAULT_LEVEL,
    DEFAULT_RESAMPLES,
    MINIMUM_RUNS,
    MINIMUM_VALID_SHARE,
    Estimate,
    Interval,
    percentile,
)

T = TypeVar("T")
Measure = Callable[[Sequence[T]], float | None]


def interval_of(values: Sequence[float], level: float, attempted: int) -> Interval | None:
    if len(values) < attempted * MINIMUM_VALID_SHARE:
        return None
    ordered = sorted(values)
    tail = (1 - level) / 2
    return Interval(percentile(ordered, tail), percentile(ordered, 1 - tail), level, len(ordered))


def bootstrap_items(
    items: Sequence[T],
    statistic: Measure[T],
    *,
    resamples: int = DEFAULT_RESAMPLES,
    level: float = DEFAULT_LEVEL,
    seed: int = 0,
) -> Interval | None:
    if len(items) < MINIMUM_RUNS:
        return None
    generator = random.Random(seed)
    values: list[float] = []
    for _ in range(resamples):
        value = statistic([items[generator.randrange(len(items))] for _ in items])
        if value is not None:
            values.append(value)
    return interval_of(values, level, resamples)


def estimate_items(
    items: Sequence[T],
    statistic: Measure[T],
    *,
    resamples: int = DEFAULT_RESAMPLES,
    seed: int = 0,
    missing: str = "there is nothing to measure it on",
) -> Estimate:
    value = statistic(items)
    if value is None:
        return Estimate(None, None, missing)
    interval = bootstrap_items(items, statistic, resamples=resamples, seed=seed)
    if interval is not None:
        return Estimate(value, interval, None)
    reason = (
        f"an interval needs at least {MINIMUM_RUNS} runs and there are {len(items)}"
        if len(items) < MINIMUM_RUNS
        else "too many resamples had nothing to measure"
    )
    return Estimate(value, None, reason)


def mean_of(values: Sequence[float]) -> float | None:
    return sum(values) / len(values) if values else None


def maximum_of(values: Sequence[float]) -> float | None:
    return max(values) if values else None
