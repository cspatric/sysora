import math
import random
import statistics
from collections.abc import Sequence
from dataclasses import dataclass

from ..evaluation.metrics import (
    DEFAULT_LEVEL,
    DEFAULT_RESAMPLES,
    MINIMUM_RUNS,
    MINIMUM_VALID_SHARE,
    Interval,
    percentile,
)


@dataclass(frozen=True)
class Rate:
    successes: int
    total: int
    value: float | None
    low: float | None
    high: float | None
    level: float


@dataclass(frozen=True)
class MeanEstimate:
    items: int
    value: float | None
    interval: Interval | None
    reason: str | None


def wilson_interval(
    successes: int, total: int, level: float = DEFAULT_LEVEL
) -> tuple[float, float]:
    if total < 1:
        raise ValueError("a Wilson interval needs at least one trial")
    if not 0 <= successes <= total:
        raise ValueError("the successes must be between 0 and the number of trials")
    if not 0.0 < level < 1.0:
        raise ValueError("the level must be above 0 and below 1")
    z = statistics.NormalDist().inv_cdf((1.0 + level) / 2.0)
    share = successes / total
    scale = 1.0 + z * z / total
    center = (share + z * z / (2.0 * total)) / scale
    spread = z * math.sqrt(share * (1.0 - share) / total + z * z / (4.0 * total * total)) / scale
    return max(0.0, center - spread), min(1.0, center + spread)


def rate(successes: int, total: int, level: float = DEFAULT_LEVEL) -> Rate:
    if total < 1:
        return Rate(successes, total, None, None, None, level)
    low, high = wilson_interval(successes, total, level)
    return Rate(successes, total, successes / total, low, high, level)


def _interval(values: list[float], level: float, attempted: int) -> Interval | None:
    if len(values) < attempted * MINIMUM_VALID_SHARE:
        return None
    ordered = sorted(values)
    tail = (1 - level) / 2
    return Interval(percentile(ordered, tail), percentile(ordered, 1 - tail), level, len(ordered))


def _too_few(items: int) -> str:
    return f"an interval needs at least {MINIMUM_RUNS} tasks and there are {items}"


def bootstrap_mean(
    values: Sequence[float],
    *,
    resamples: int = DEFAULT_RESAMPLES,
    level: float = DEFAULT_LEVEL,
    seed: int = 0,
) -> MeanEstimate:
    if not values:
        return MeanEstimate(0, None, None, "there are no tasks to measure it on")
    mean = sum(values) / len(values)
    if len(values) < MINIMUM_RUNS:
        return MeanEstimate(len(values), mean, None, _too_few(len(values)))
    generator = random.Random(seed)
    sampled = [
        sum(values[generator.randrange(len(values))] for _ in values) / len(values)
        for _ in range(resamples)
    ]
    return MeanEstimate(len(values), mean, _interval(sampled, level, resamples), None)


def paired_difference(
    first: Sequence[float],
    second: Sequence[float],
    *,
    resamples: int = DEFAULT_RESAMPLES,
    level: float = DEFAULT_LEVEL,
    seed: int = 0,
) -> MeanEstimate:
    if len(first) != len(second):
        raise ValueError("a paired comparison needs the same tasks on both sides")
    if not first:
        return MeanEstimate(0, None, None, "there are no tasks to compare on")
    differences = [left - right for left, right in zip(first, second, strict=True)]
    mean = sum(differences) / len(differences)
    if len(differences) < MINIMUM_RUNS:
        return MeanEstimate(len(differences), mean, None, _too_few(len(differences)))
    generator = random.Random(seed)
    sampled = [
        sum(differences[generator.randrange(len(differences))] for _ in differences)
        / len(differences)
        for _ in range(resamples)
    ]
    return MeanEstimate(len(differences), mean, _interval(sampled, level, resamples), None)
