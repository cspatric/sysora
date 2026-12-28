import hashlib
import json
import random
import tomllib
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path

from .metrics import (
    DEFAULT_RESAMPLES,
    MINIMUM_RUNS,
    MINIMUM_VALID_SHARE,
    Estimate,
    EvaluationError,
    RunScore,
    Statistic,
    false_alarms_per_day,
    median_delay_seconds,
    paired_difference,
    precision,
    recall,
)

FAMILY_SCHEMA = 1
ALPHA = 0.05
EXACT_LIMIT = 14
DEFAULT_PERMUTATIONS = 10_000
TOLERANCE = 1e-12
NOTHING_TO_MEASURE = "a detector has nothing to measure on these runs"

METRICS: Mapping[str, Statistic] = {
    "recall": recall,
    "precision": precision,
    "false_alarms_per_day": false_alarms_per_day,
    "median_delay": median_delay_seconds,
}


@dataclass(frozen=True)
class Comparison:
    first: str
    second: str
    metric: str


@dataclass(frozen=True)
class Family:
    name: str
    alpha: float
    comparisons: tuple[Comparison, ...]

    def document(self) -> dict[str, object]:
        return {
            "schema": FAMILY_SCHEMA,
            "name": self.name,
            "alpha": self.alpha,
            "comparisons": [
                {"first": item.first, "second": item.second, "metric": item.metric}
                for item in self.comparisons
            ],
        }

    def digest(self) -> str:
        text = json.dumps(self.document(), sort_keys=True, separators=(",", ":"))
        return hashlib.sha256(text.encode("utf-8")).hexdigest()


PAIRS = (("b0", "b1"), ("b0", "b2"), ("b0", "b3"), ("b2", "b1"))
PRIMARY = ("recall", "false_alarms_per_day")
DEFAULT_FAMILY = Family(
    "lab-baselines",
    ALPHA,
    tuple(Comparison(first, second, metric) for first, second in PAIRS for metric in PRIMARY),
)


def parse_family(text: str) -> Family:
    try:
        document = tomllib.loads(text)
    except tomllib.TOMLDecodeError as error:
        raise EvaluationError(f"the family is not valid TOML: {error}") from error
    if document.get("schema") != FAMILY_SCHEMA:
        raise EvaluationError(
            f"the family has schema {document.get('schema')!r}, "
            f"this reader supports {FAMILY_SCHEMA}"
        )
    name = document.get("name")
    alpha = document.get("alpha", ALPHA)
    if not isinstance(name, str) or not name.strip():
        raise EvaluationError("the family needs a name")
    if isinstance(alpha, bool) or not isinstance(alpha, int | float) or not 0 < alpha < 1:
        raise EvaluationError("alpha is a number above 0 and below 1")
    found: list[Comparison] = []
    for raw in document.get("comparison", []):
        first, second, metric = raw.get("first"), raw.get("second"), raw.get("metric")
        if not all(isinstance(value, str) and value for value in (first, second, metric)):
            raise EvaluationError("every comparison needs a first, a second and a metric")
        if metric not in METRICS:
            raise EvaluationError(f"unknown metric {metric!r}; the metrics are {sorted(METRICS)}")
        if first == second:
            raise EvaluationError(f"a comparison of {first!r} with itself is not a comparison")
        found.append(Comparison(first, second, metric))
    if not found:
        raise EvaluationError("the family has no comparison")
    if len(set(found)) != len(found):
        raise EvaluationError("the family lists a comparison twice")
    return Family(name, float(alpha), tuple(found))


def read_family(path: Path) -> Family:
    return parse_family(path.read_text(encoding="utf-8"))


def require_runs(count: int) -> str | None:
    if count < MINIMUM_RUNS:
        return f"at least {MINIMUM_RUNS} runs per condition are required and there are {count}"
    return None


@dataclass(frozen=True)
class SignFlip:
    difference: float | None
    p_value: float | None
    method: str | None
    permutations: int
    reason: str | None


def _swapped(
    first: Sequence[RunScore], second: Sequence[RunScore], mask: int
) -> tuple[list[RunScore], list[RunScore]]:
    left = [second[index] if mask >> index & 1 else first[index] for index in range(len(first))]
    right = [first[index] if mask >> index & 1 else second[index] for index in range(len(first))]
    return left, right


def sign_flip_test(
    first: Sequence[RunScore],
    second: Sequence[RunScore],
    statistic: Statistic,
    *,
    permutations: int = DEFAULT_PERMUTATIONS,
    seed: int = 0,
    exact_limit: int = EXACT_LIMIT,
) -> SignFlip:
    if len(first) != len(second):
        raise EvaluationError("a paired test needs the same runs on both sides")
    reason = require_runs(len(first))
    if reason is not None:
        return SignFlip(None, None, None, 0, reason)
    left, right = statistic(first), statistic(second)
    if left is None or right is None:
        return SignFlip(None, None, None, 0, NOTHING_TO_MEASURE)
    observed = left - right
    exact = len(first) <= exact_limit
    if exact:
        masks: Sequence[int] = range(2 ** len(first))
    else:
        generator = random.Random(seed)
        masks = [generator.getrandbits(len(first)) for _ in range(permutations)]
    counted = extreme = 0
    for mask in masks:
        swapped_left, swapped_right = _swapped(first, second, mask)
        a, b = statistic(swapped_left), statistic(swapped_right)
        if a is None or b is None:
            continue
        counted += 1
        extreme += 1 if abs(a - b) >= abs(observed) - TOLERANCE else 0
    if counted < len(masks) * MINIMUM_VALID_SHARE:
        return SignFlip(
            observed, None, None, counted, "too many permutations had nothing to measure"
        )
    if exact:
        method = f"exact over {counted} sign flips"
        return SignFlip(observed, extreme / counted, method, counted, None)
    method = f"seeded Monte Carlo over {counted} sign flips (seed {seed})"
    return SignFlip(observed, (1 + extreme) / (1 + counted), method, counted, None)


@dataclass(frozen=True)
class Adjusted:
    p_value: float | None
    adjusted: float | None
    reject: bool | None


def holm_bonferroni(p_values: Sequence[float | None], alpha: float = ALPHA) -> tuple[Adjusted, ...]:
    family = len(p_values)
    result = [Adjusted(value, None, None) for value in p_values]
    available = sorted(
        (index for index, value in enumerate(p_values) if value is not None),
        key=lambda index: (p_values[index] or 0.0, index),
    )
    running = 0.0
    for rank, index in enumerate(available):
        value = p_values[index] or 0.0
        running = max(running, min(1.0, (family - rank) * value))
        result[index] = Adjusted(value, running, running <= alpha)
    return tuple(result)


@dataclass(frozen=True)
class Outcome:
    comparison: Comparison
    difference: Estimate
    test: SignFlip
    adjusted: Adjusted


def _difference(
    first: Sequence[RunScore],
    second: Sequence[RunScore],
    statistic: Statistic,
    resamples: int,
    seed: int,
) -> Estimate:
    left, right = statistic(first), statistic(second)
    if left is None or right is None:
        return Estimate(None, None, NOTHING_TO_MEASURE)
    interval = paired_difference(first, second, statistic, resamples=resamples, seed=seed)
    if interval is None:
        reason = require_runs(len(first)) or "too many resamples had nothing to measure"
        return Estimate(left - right, None, reason)
    return Estimate(left - right, interval, None)


def _aligned(
    first: Mapping[str, RunScore], second: Mapping[str, RunScore]
) -> tuple[list[RunScore], list[RunScore]]:
    names = sorted(set(first) & set(second))
    return [first[name] for name in names], [second[name] for name in names]


def evaluate_family(
    family: Family,
    scores: Mapping[str, Mapping[str, RunScore]],
    *,
    resamples: int = DEFAULT_RESAMPLES,
    permutations: int = DEFAULT_PERMUTATIONS,
    seed: int = 0,
) -> tuple[Outcome, ...]:
    tests: list[SignFlip] = []
    differences: list[Estimate] = []
    for index, item in enumerate(family.comparisons):
        absent = [name for name in (item.first, item.second) if name not in scores]
        if absent:
            reason = f"{' and '.join(absent)} was not run, so the comparison is not made"
            tests.append(SignFlip(None, None, None, 0, reason))
            differences.append(Estimate(None, None, reason))
            continue
        statistic = METRICS[item.metric]
        first, second = _aligned(scores[item.first], scores[item.second])
        tests.append(
            sign_flip_test(first, second, statistic, permutations=permutations, seed=seed + index)
        )
        differences.append(_difference(first, second, statistic, resamples, seed + index))
    adjusted = holm_bonferroni([test.p_value for test in tests], family.alpha)
    return tuple(
        Outcome(item, differences[index], tests[index], adjusted[index])
        for index, item in enumerate(family.comparisons)
    )
