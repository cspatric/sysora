import math
from collections.abc import Sequence
from dataclasses import dataclass

from .metrics import EvaluationError

DEFAULT_BINS = 10
MINIMUM_FOR_BINS = 30
EPSILON = 1e-9
NO_PROBABILITIES = "no probability was stated, so there is nothing to calibrate"
NO_INTERVALS = "no interval was stated, so there is nothing to cover"


@dataclass(frozen=True)
class ReliabilityBin:
    low: float
    high: float
    count: int
    mean_confidence: float | None
    observed_rate: float | None


@dataclass(frozen=True)
class Calibration:
    ece: float | None
    count: int
    bins: tuple[ReliabilityBin, ...]
    reason: str | None
    caveat: str | None = None


@dataclass(frozen=True)
class Coverage:
    covered: int
    total: int
    rate: float | None
    nominal: float | None
    deviation: float | None
    reason: str | None


def expected_calibration_error(
    cases: Sequence[tuple[float, bool]], bins: int = DEFAULT_BINS
) -> Calibration:
    if bins < 1:
        raise EvaluationError("the reliability diagram needs at least one bin")
    for probability, _ in cases:
        if math.isnan(probability) or not 0.0 <= probability <= 1.0:
            raise EvaluationError(f"{probability!r} is not a probability")
    if not cases:
        return Calibration(None, 0, (), NO_PROBABILITIES)
    members: list[list[tuple[float, bool]]] = [[] for _ in range(bins)]
    for probability, outcome in cases:
        members[min(int(probability * bins), bins - 1)].append((probability, outcome))
    total = len(cases)
    error = 0.0
    rows = []
    for index, group in enumerate(members):
        low, high = index / bins, (index + 1) / bins
        if not group:
            rows.append(ReliabilityBin(low, high, 0, None, None))
            continue
        confidence = sum(probability for probability, _ in group) / len(group)
        observed = sum(1 for _, outcome in group if outcome) / len(group)
        error += len(group) / total * abs(observed - confidence)
        rows.append(ReliabilityBin(low, high, len(group), confidence, observed))
    caveat = (
        f"only {total} stated probabilities: the bins are too thin to read reliably"
        if total < MINIMUM_FOR_BINS
        else None
    )
    return Calibration(error, total, tuple(rows), None, caveat)


def coverage_of_counts(covered: int, total: int, nominal: float | None = None) -> Coverage:
    if nominal is not None and not 0.0 < nominal < 1.0:
        raise EvaluationError("the stated level of an interval is a share between 0 and 1")
    if total <= 0:
        return Coverage(0, 0, None, nominal, None, NO_INTERVALS)
    rate = covered / total
    deviation = None if nominal is None else rate - nominal
    return Coverage(covered, total, rate, nominal, deviation, None)


def interval_coverage(
    cases: Sequence[tuple[float, float, float]], nominal: float | None = None
) -> Coverage:
    covered = 0
    for low, high, actual in cases:
        if math.isnan(low) or math.isnan(high) or math.isnan(actual) or high < low:
            raise EvaluationError("an interval needs a low end that does not exceed the high end")
        covered += 1 if low <= actual <= high else 0
    return coverage_of_counts(covered, len(cases), nominal)


def within_tolerance(coverage: Coverage, tolerance: float) -> bool | None:
    if coverage.deviation is None:
        return None
    return abs(coverage.deviation) <= tolerance + EPSILON
