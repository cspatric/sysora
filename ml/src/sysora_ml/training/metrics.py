import math
from collections.abc import Sequence
from dataclasses import dataclass

from ..manifest import Thresholds

FLOOR = 1e-6
RESOLUTION = 1e6


class MetricError(ValueError):
    pass


@dataclass(frozen=True)
class Confusion:
    true_positives: int
    false_positives: int
    true_negatives: int
    false_negatives: int

    @property
    def recall(self) -> float | None:
        positives = self.true_positives + self.false_negatives
        return self.true_positives / positives if positives else None

    @property
    def false_positive_rate(self) -> float | None:
        negatives = self.false_positives + self.true_negatives
        return self.false_positives / negatives if negatives else None

    @property
    def precision(self) -> float | None:
        flagged = self.true_positives + self.false_positives
        return self.true_positives / flagged if flagged else None


def _check(scores: Sequence[float], labels: Sequence[bool]) -> None:
    if len(scores) != len(labels):
        raise MetricError("every score needs a label")
    if any(not math.isfinite(score) for score in scores):
        raise MetricError("a score is not finite")


def roc_auc(scores: Sequence[float], labels: Sequence[bool]) -> float | None:
    _check(scores, labels)
    positives = sum(labels)
    negatives = len(labels) - positives
    if positives == 0 or negatives == 0:
        return None
    order = sorted(range(len(scores)), key=lambda index: scores[index])
    rank_sum = 0.0
    start = 0
    while start < len(order):
        stop = start
        while stop + 1 < len(order) and scores[order[stop + 1]] == scores[order[start]]:
            stop += 1
        average_rank = (start + stop) / 2.0 + 1.0
        rank_sum += average_rank * sum(1 for index in order[start : stop + 1] if labels[index])
        start = stop + 1
    return (rank_sum - positives * (positives + 1) / 2.0) / (positives * negatives)


def average_precision(scores: Sequence[float], labels: Sequence[bool]) -> float | None:
    _check(scores, labels)
    positives = sum(labels)
    if positives == 0:
        return None
    order = sorted(range(len(scores)), key=lambda index: -scores[index])
    found = 0
    seen = 0
    total = 0.0
    start = 0
    while start < len(order):
        stop = start
        while stop + 1 < len(order) and scores[order[stop + 1]] == scores[order[start]]:
            stop += 1
        group_positives = sum(1 for index in order[start : stop + 1] if labels[index])
        found += group_positives
        seen += stop - start + 1
        total += group_positives * (found / seen)
        start = stop + 1
    return total / positives


def confusion(scores: Sequence[float], labels: Sequence[bool], threshold: float) -> Confusion:
    _check(scores, labels)
    true_positives = false_positives = true_negatives = false_negatives = 0
    for score, label in zip(scores, labels, strict=True):
        flagged = score >= threshold
        if label:
            true_positives += flagged
            false_negatives += not flagged
        else:
            false_positives += flagged
            true_negatives += not flagged
    return Confusion(true_positives, false_positives, true_negatives, false_negatives)


def cutoff(negative_scores: Sequence[float], rate: float) -> float:
    if not 0.0 < rate < 1.0:
        raise MetricError("the false positive rate must be between 0 and 1, exclusive")
    if not negative_scores:
        raise MetricError("a cutoff needs negative examples")
    allowed = math.floor(rate * len(negative_scores))
    boundary = sorted(negative_scores, reverse=True)[allowed]
    raised = math.ceil(math.nextafter(boundary, math.inf) * RESOLUTION) / RESOLUTION
    return min(max(raised, FLOOR), 1.0)


def choose_thresholds(
    negative_scores: Sequence[float],
    warning_rate: float = 0.01,
    critical_rate: float = 0.001,
    *,
    warning_floor: float = 0.0,
    critical_floor: float = 0.0,
) -> Thresholds:
    if critical_rate > warning_rate:
        raise MetricError("the critical rate cannot be higher than the warning rate")
    if not (0.0 <= warning_floor <= 1.0 and 0.0 <= critical_floor <= 1.0):
        raise MetricError("a threshold floor must be between 0 and 1")
    warning = max(cutoff(negative_scores, warning_rate), warning_floor)
    critical = max(cutoff(negative_scores, critical_rate), warning, critical_floor)
    thresholds = Thresholds(warning=warning, critical=critical)
    thresholds.validate()
    return thresholds
