import math
import random
from collections.abc import Callable, Sequence
from dataclasses import dataclass

from .alerts import Alert
from .timeline import Condition, Fault

MILLISECONDS = 1_000
MILLISECONDS_PER_DAY = 86_400_000
MINIMUM_RUNS = 5
DEFAULT_RESAMPLES = 2_000
DEFAULT_LEVEL = 0.95
MINIMUM_VALID_SHARE = 0.9


class EvaluationError(ValueError):
    pass


@dataclass(frozen=True)
class FaultOutcome:
    fault: str
    detected: bool
    delay_ms: int | None
    alerts: int


@dataclass(frozen=True)
class RunScore:
    faults: int
    detected: int
    alerts: int
    relevant: int
    unattributed: int
    spurious: int
    known: int
    fault_free_ms: int
    delays_ms: tuple[int, ...]
    outcomes: tuple[FaultOutcome, ...]

    @property
    def fault_free_days(self) -> float:
        return self.fault_free_ms / MILLISECONDS_PER_DAY


@dataclass(frozen=True)
class Interval:
    low: float
    high: float
    level: float
    resamples: int


@dataclass(frozen=True)
class Estimate:
    value: float | None
    interval: Interval | None
    reason: str | None


def _union_ms(windows: Sequence[tuple[int, int]]) -> int:
    total = 0
    reach: int | None = None
    start = 0
    for low, high in sorted(windows):
        if reach is None or low > reach:
            if reach is not None:
                total += reach - start
            start, reach = low, high
        else:
            reach = max(reach, high)
    if reach is not None:
        total += reach - start
    return total


def score_run(
    span: tuple[int, int],
    faults: Sequence[Fault],
    alerts: Sequence[Alert],
    conditions: Sequence[Condition] = (),
) -> RunScore:
    begin, finish = span
    if finish < begin:
        raise EvaluationError("the span of the run ends before it starts")
    for alert in alerts:
        if not begin <= alert.at <= finish:
            raise EvaluationError(
                f"an alert at {alert.at} lies outside the span of the run, so the alerts "
                "and the trace do not belong together"
            )
    clipped = [
        (max(fault.window_start, begin), min(fault.window_end, finish))
        for fault in faults
        if fault.window_end >= begin and fault.window_start <= finish
    ]
    fault_free = (finish - begin) - _union_ms(clipped)
    relevant = unattributed = spurious = known = 0
    first: dict[str, int] = {}
    counts: dict[str, int] = {fault.id: 0 for fault in faults}
    for alert in alerts:
        if any(condition.matches(alert) for condition in conditions):
            known += 1
            continue
        covering = [fault for fault in faults if fault.covers(alert.at)]
        admitting = [fault for fault in covering if fault.admits(alert)]
        if admitting:
            relevant += 1
            for fault in admitting:
                counts[fault.id] += 1
                first[fault.id] = min(first.get(fault.id, alert.at), alert.at)
        elif covering:
            unattributed += 1
        else:
            spurious += 1
    outcomes = tuple(
        FaultOutcome(
            fault=fault.id,
            detected=fault.id in first,
            delay_ms=first[fault.id] - fault.onset if fault.id in first else None,
            alerts=counts[fault.id],
        )
        for fault in faults
    )
    delays = tuple(outcome.delay_ms for outcome in outcomes if outcome.delay_ms is not None)
    return RunScore(
        faults=len(faults),
        detected=sum(1 for outcome in outcomes if outcome.detected),
        alerts=len(alerts) - known,
        relevant=relevant,
        unattributed=unattributed,
        spurious=spurious,
        known=known,
        fault_free_ms=fault_free,
        delays_ms=delays,
        outcomes=outcomes,
    )


def recall(runs: Sequence[RunScore]) -> float | None:
    faults = sum(run.faults for run in runs)
    return sum(run.detected for run in runs) / faults if faults else None


def precision(runs: Sequence[RunScore]) -> float | None:
    alerts = sum(run.alerts for run in runs)
    return sum(run.relevant for run in runs) / alerts if alerts else None


def false_alarms_per_day(runs: Sequence[RunScore]) -> float | None:
    free = sum(run.fault_free_ms for run in runs)
    if free <= 0:
        return None
    return sum(run.spurious for run in runs) / (free / MILLISECONDS_PER_DAY)


def median_delay_seconds(runs: Sequence[RunScore]) -> float | None:
    delays = sorted(delay for run in runs for delay in run.delays_ms)
    if not delays:
        return None
    middle = len(delays) // 2
    value = delays[middle] if len(delays) % 2 else (delays[middle - 1] + delays[middle]) / 2
    return value / MILLISECONDS


Statistic = Callable[[Sequence[RunScore]], float | None]


def percentile(ordered: Sequence[float], share: float) -> float:
    if not ordered:
        raise EvaluationError("a percentile needs at least one value")
    position = share * (len(ordered) - 1)
    below = math.floor(position)
    above = math.ceil(position)
    if below == above:
        return ordered[below]
    weight = position - below
    return ordered[below] * (1 - weight) + ordered[above] * weight


def _interval(values: list[float], level: float, attempted: int) -> Interval | None:
    if len(values) < attempted * MINIMUM_VALID_SHARE:
        return None
    ordered = sorted(values)
    tail = (1 - level) / 2
    return Interval(percentile(ordered, tail), percentile(ordered, 1 - tail), level, len(ordered))


def bootstrap(
    runs: Sequence[RunScore],
    statistic: Statistic,
    *,
    resamples: int = DEFAULT_RESAMPLES,
    level: float = DEFAULT_LEVEL,
    seed: int = 0,
) -> Interval | None:
    if len(runs) < MINIMUM_RUNS:
        return None
    generator = random.Random(seed)
    values: list[float] = []
    for _ in range(resamples):
        sample = [runs[generator.randrange(len(runs))] for _ in runs]
        value = statistic(sample)
        if value is not None:
            values.append(value)
    return _interval(values, level, resamples)


def paired_difference(
    first: Sequence[RunScore],
    second: Sequence[RunScore],
    statistic: Statistic,
    *,
    resamples: int = DEFAULT_RESAMPLES,
    level: float = DEFAULT_LEVEL,
    seed: int = 0,
) -> Interval | None:
    if len(first) != len(second):
        raise EvaluationError("a paired comparison needs the same runs on both sides")
    if len(first) < MINIMUM_RUNS:
        return None
    generator = random.Random(seed)
    values: list[float] = []
    for _ in range(resamples):
        picks = [generator.randrange(len(first)) for _ in first]
        left = statistic([first[pick] for pick in picks])
        right = statistic([second[pick] for pick in picks])
        if left is not None and right is not None:
            values.append(left - right)
    return _interval(values, level, resamples)


def estimate(
    runs: Sequence[RunScore],
    statistic: Statistic,
    *,
    resamples: int = DEFAULT_RESAMPLES,
    seed: int = 0,
    missing: str = "there is nothing to measure it on",
) -> Estimate:
    value = statistic(runs)
    if value is None:
        return Estimate(None, None, missing)
    interval = bootstrap(runs, statistic, resamples=resamples, seed=seed)
    if interval is None:
        reason = (
            f"an interval needs at least {MINIMUM_RUNS} runs and there are {len(runs)}"
            if len(runs) < MINIMUM_RUNS
            else "too many resamples had nothing to measure"
        )
        return Estimate(value, None, reason)
    return Estimate(value, interval, None)
