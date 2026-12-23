import math
import random
from collections.abc import Callable, Sequence
from dataclasses import dataclass
from itertools import pairwise
from operator import itemgetter

from .metrics import (
    DEFAULT_LEVEL,
    DEFAULT_RESAMPLES,
    MILLISECONDS_PER_DAY,
    MINIMUM_RUNS,
    Estimate,
    RunScore,
    false_alarms_per_day,
    recall,
    score_run,
)
from .scores import ScoreTable
from .summary import interval_of
from .timeline import Condition, Fault

DEFAULT_LIMIT = 64
DEFAULT_TARGETS = (0.5, 0.8)
TOLERANCE = 1e-12


@dataclass(frozen=True)
class RunInput:
    table: ScoreTable
    span: tuple[int, int]
    faults: tuple[Fault, ...]
    conditions: tuple[Condition, ...] = ()


@dataclass(frozen=True)
class Point:
    threshold: float
    recall: float | None
    false_alarms_per_day: float | None


@dataclass(frozen=True)
class SinglePoint:
    recall: float | None
    false_alarms_per_day: float | None
    label: str = "one operating point: the rules have no threshold to sweep"


@dataclass(frozen=True)
class AtRecall:
    target: float
    reached: bool
    threshold: float | None
    recall: float | None
    false_alarms_per_day: Estimate
    best_recall: float | None
    reason: str | None


def single_point(scores: Sequence[RunScore]) -> SinglePoint:
    return SinglePoint(recall(scores), false_alarms_per_day(scores))


def candidate_thresholds(
    inputs: Sequence[RunInput], limit: int = DEFAULT_LIMIT
) -> tuple[float, ...]:
    declared = {item.table.gating.threshold for item in inputs}
    levels = sorted({level for item in inputs for level in item.table.levels if level > 0})
    chosen: set[float] = set(declared)
    if levels:
        chosen.add(levels[0] / 2)
        chosen.update((low + high) / 2 for low, high in pairwise(levels))
        chosen.add(levels[-1] * 1.01)
    ordered = sorted(chosen)
    if len(ordered) <= limit:
        return tuple(ordered)
    step = (len(ordered) - 1) / (limit - 1)
    picked = {ordered[round(index * step)] for index in range(limit)} | declared
    return tuple(sorted(picked))


@dataclass(frozen=True)
class Curve:
    thresholds: tuple[float, ...]
    detected: tuple[tuple[int, ...], ...]
    faults: tuple[tuple[int, ...], ...]
    spurious: tuple[tuple[int, ...], ...]
    free_ms: tuple[tuple[int, ...], ...]

    @property
    def runs(self) -> int:
        return len(self.detected[0]) if self.detected else 0

    def points(self, picks: Sequence[int]) -> list[Point]:
        getter = _getter(picks)
        found = []
        for index, threshold in enumerate(self.thresholds):
            faults = sum(getter(self.faults[index]))
            free = sum(getter(self.free_ms[index]))
            found.append(
                Point(
                    threshold,
                    sum(getter(self.detected[index])) / faults if faults else None,
                    sum(getter(self.spurious[index])) / (free / MILLISECONDS_PER_DAY)
                    if free > 0
                    else None,
                )
            )
        return found


def _getter(picks: Sequence[int]) -> Callable[[tuple[int, ...]], tuple[int, ...]]:
    if len(picks) == 1:
        only = picks[0]
        return lambda column: (column[only],)
    return itemgetter(*picks)


def build_curve(inputs: Sequence[RunInput], thresholds: Sequence[float]) -> Curve:
    rows: list[list[RunScore]] = [[] for _ in thresholds]
    for item in inputs:
        for index, threshold in enumerate(thresholds):
            alerts = item.table.alerts_at(threshold)
            rows[index].append(score_run(item.span, item.faults, alerts, item.conditions))
    return Curve(
        tuple(thresholds),
        tuple(tuple(run.detected for run in row) for row in rows),
        tuple(tuple(run.faults for run in row) for row in rows),
        tuple(tuple(run.spurious for run in row) for row in rows),
        tuple(tuple(run.fault_free_ms for run in row) for row in rows),
    )


def best_point(points: Sequence[Point], target: float) -> Point | None:
    best: Point | None = None
    best_key = (math.inf, math.inf, math.inf)
    for point in points:
        reached, alarms = point.recall, point.false_alarms_per_day
        if reached is None or alarms is None or reached < target - TOLERANCE:
            continue
        key = (alarms, -reached, -point.threshold)
        if best is None or key < best_key:
            best, best_key = point, key
    return best


def at_recall(
    curve: Curve,
    target: float,
    *,
    resamples: int = DEFAULT_RESAMPLES,
    seed: int = 0,
) -> AtRecall:
    if not 0 < target <= 1:
        raise ValueError("a recall target is a share above 0 and at most 1")
    if not curve.thresholds or curve.runs == 0:
        return AtRecall(
            target, False, None, None, Estimate(None, None, "there are no runs"), None, "no runs"
        )
    everyone = list(range(curve.runs))
    points = curve.points(everyone)
    best = best_point(points, target)
    recalls = [point.recall for point in points if point.recall is not None]
    top = max(recalls) if recalls else None
    if best is None or best.false_alarms_per_day is None:
        if top is not None and all(point.false_alarms_per_day is None for point in points):
            reason = (
                "false alarms per day need fault-free time, and the faults cover the whole trace"
            )
        else:
            reason = f"recall not reachable: no threshold gives {target:.2f}" + (
                f", the highest recall any threshold gives is {top:.3f}" if top is not None else ""
            )
        return AtRecall(target, False, None, None, Estimate(None, None, reason), top, reason)
    if curve.runs < MINIMUM_RUNS:
        reason = f"an interval needs at least {MINIMUM_RUNS} runs and there are {curve.runs}"
        estimate = Estimate(best.false_alarms_per_day, None, reason)
        return AtRecall(target, True, best.threshold, best.recall, estimate, top, None)
    generator = random.Random(seed)
    values: list[float] = []
    for _ in range(resamples):
        picks = [generator.randrange(curve.runs) for _ in everyone]
        found = best_point(curve.points(picks), target)
        if found is not None and found.false_alarms_per_day is not None:
            values.append(found.false_alarms_per_day)
    interval = interval_of(values, DEFAULT_LEVEL, resamples)
    note = None if interval else "too many resamples did not reach the recall"
    estimate = Estimate(best.false_alarms_per_day, interval, note)
    return AtRecall(target, True, best.threshold, best.recall, estimate, top, None)
