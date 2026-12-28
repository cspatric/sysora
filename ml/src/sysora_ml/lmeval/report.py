import json
from collections import defaultdict
from collections.abc import Mapping, Sequence
from dataclasses import dataclass

from ..evaluation.metrics import DEFAULT_LEVEL, DEFAULT_RESAMPLES
from .runner import OUTCOMES, REGRESSION, RESOLVED, InputError, Result
from .stats import MeanEstimate, Rate, bootstrap_mean, paired_difference, rate

SANDBOX_NOTICE = (
    "attempts ran with the LocalExecutor, which is NOT A SANDBOX: use it for trusted "
    "synthetic tasks only"
)


@dataclass(frozen=True)
class PatchSummary:
    attempts: int
    outcomes: Mapping[str, int]
    resolution: Rate
    regression: Rate
    resolution_by_seed: Mapping[int, Rate]
    resolution_by_task: MeanEstimate


@dataclass(frozen=True)
class DiagnosisSummary:
    attempts: int
    expecting_diagnosis: int
    mechanism: Rate
    culprit_hits: Mapping[int, Rate]
    abstention: Rate
    false_abstentions: int
    false_diagnoses: int


@dataclass(frozen=True)
class ArmReport:
    name: str
    tasks: int
    seeds: tuple[int, ...]
    missing: int
    patch: PatchSummary | None
    diagnosis: DiagnosisSummary | None
    tool_calls: Rate
    tool_attempts: int


@dataclass(frozen=True)
class Comparison:
    first: str
    second: str
    tasks: int
    resolution: MeanEstimate | None
    regression: MeanEstimate | None
    mechanism: MeanEstimate | None


def _patch_summary(
    results: Sequence[Result], level: float, resamples: int, seed: int
) -> PatchSummary | None:
    mine = [result for result in results if result.kind == "patch"]
    if not mine:
        return None
    counts = {
        outcome: sum(1 for result in mine if result.outcome == outcome) for outcome in OUTCOMES
    }
    by_seed: dict[int, list[Result]] = defaultdict(list)
    for result in mine:
        by_seed[result.seed].append(result)
    per_task = _per_task(mine, "resolution")
    return PatchSummary(
        attempts=len(mine),
        outcomes=counts,
        resolution=rate(counts[RESOLVED], len(mine), level),
        regression=rate(counts[REGRESSION], len(mine), level),
        resolution_by_seed={
            seed_value: rate(
                sum(1 for item in items if item.outcome == RESOLVED), len(items), level
            )
            for seed_value, items in sorted(by_seed.items())
        },
        resolution_by_task=bootstrap_mean(
            [per_task[task] for task in sorted(per_task)],
            resamples=resamples,
            level=level,
            seed=seed,
        ),
    )


def _diagnosis_summary(results: Sequence[Result], level: float) -> DiagnosisSummary | None:
    scores = [result.diagnosis for result in results if result.diagnosis is not None]
    if not scores:
        return None
    expecting = [score for score in scores if not score.expected_abstain]
    ranks = sorted({rank for score in expecting for rank, _ in score.culprit_hits})
    return DiagnosisSummary(
        attempts=len(scores),
        expecting_diagnosis=len(expecting),
        mechanism=rate(
            sum(1 for score in expecting if score.mechanism_correct), len(expecting), level
        ),
        culprit_hits={
            rank: rate(
                sum(1 for score in expecting if dict(score.culprit_hits)[rank]),
                len(expecting),
                level,
            )
            for rank in ranks
        },
        abstention=rate(sum(1 for score in scores if score.abstention_correct), len(scores), level),
        false_abstentions=sum(1 for s in scores if s.abstained and not s.expected_abstain),
        false_diagnoses=sum(1 for s in scores if not s.abstained and s.expected_abstain),
    )


def summarize(
    name: str,
    results: Sequence[Result],
    tasks: int,
    missing: int,
    *,
    level: float = DEFAULT_LEVEL,
    resamples: int = DEFAULT_RESAMPLES,
    seed: int = 0,
) -> ArmReport:
    reported = [result.tool_calls for result in results if result.tool_calls is not None]
    return ArmReport(
        name=name,
        tasks=tasks,
        seeds=tuple(sorted({result.seed for result in results})),
        missing=missing,
        patch=_patch_summary(results, level, resamples, seed),
        diagnosis=_diagnosis_summary(results, level),
        tool_calls=rate(
            sum(item.valid for item in reported), sum(item.total for item in reported), level
        ),
        tool_attempts=len(reported),
    )


def _grid(results: Sequence[Result]) -> set[tuple[str, int]]:
    return {(result.task_id, result.seed) for result in results}


def _per_task(results: Sequence[Result], value: str) -> dict[str, float]:
    scores: dict[str, list[float]] = defaultdict(list)
    for result in results:
        if value == "resolution" and result.kind == "patch":
            scores[result.task_id].append(float(result.outcome == RESOLVED))
        elif value == "regression" and result.kind == "patch":
            scores[result.task_id].append(float(result.outcome == REGRESSION))
        elif (
            value == "mechanism"
            and result.diagnosis is not None
            and not result.diagnosis.expected_abstain
        ):
            scores[result.task_id].append(float(bool(result.diagnosis.mechanism_correct)))
    return {task: sum(items) / len(items) for task, items in scores.items()}


def _paired(
    first: Sequence[Result],
    second: Sequence[Result],
    value: str,
    *,
    resamples: int,
    level: float,
    seed: int,
) -> MeanEstimate | None:
    left, right = _per_task(first, value), _per_task(second, value)
    if not left:
        return None
    tasks = sorted(left)
    return paired_difference(
        [left[task] for task in tasks],
        [right[task] for task in tasks],
        resamples=resamples,
        level=level,
        seed=seed,
    )


def compare(
    first: tuple[str, Sequence[Result]],
    second: tuple[str, Sequence[Result]],
    *,
    resamples: int = DEFAULT_RESAMPLES,
    level: float = DEFAULT_LEVEL,
    seed: int = 0,
) -> Comparison:
    (first_name, left), (second_name, right) = first, second
    if _grid(left) != _grid(right):
        different = sorted(_grid(left) ^ _grid(right))
        shown = ", ".join(f"{task} seed {number}" for task, number in different[:5])
        raise InputError(f"the two arms do not cover the same tasks and seeds, for example {shown}")

    def paired(value: str) -> MeanEstimate | None:
        return _paired(left, right, value, resamples=resamples, level=level, seed=seed)

    return Comparison(
        first=first_name,
        second=second_name,
        tasks=len({result.task_id for result in left}),
        resolution=paired("resolution"),
        regression=paired("regression"),
        mechanism=paired("mechanism"),
    )


def _rate_text(found: Rate) -> str:
    if found.value is None or found.low is None or found.high is None:
        return "not measured: there is nothing to count"
    return (
        f"{found.value:.3f} ({found.successes}/{found.total}), "
        f"Wilson {found.level:.0%} [{found.low:.3f}, {found.high:.3f}]"
    )


def _estimate_text(found: MeanEstimate | None) -> str:
    if found is None:
        return "not measured: no task of this kind"
    if found.value is None:
        return f"not measured: {found.reason}"
    if found.interval is None:
        return f"{found.value:+.3f} over {found.items} tasks, no interval: {found.reason}"
    return (
        f"{found.value:+.3f} over {found.items} tasks, bootstrap {found.interval.level:.0%} "
        f"[{found.interval.low:+.3f}, {found.interval.high:+.3f}] "
        f"({found.interval.resamples} resamples)"
    )


def _arm_lines(arm: ArmReport) -> list[str]:
    seeds = " ".join(str(seed) for seed in arm.seeds)
    lines = [f"arm {arm.name}: {arm.tasks} tasks, seeds {seeds}"]
    if arm.missing:
        lines.append(f"  {arm.missing} attempts are missing and count as nothing")
    if arm.patch is not None:
        patch = arm.patch
        counted = ", ".join(f"{name} {patch.outcomes[name]}" for name in OUTCOMES)
        lines += [
            f"  patch attempts {patch.attempts}: {counted}",
            f"  resolution rate {_rate_text(patch.resolution)}",
            f"  regression rate {_rate_text(patch.regression)}",
            f"  resolution by task, seeds averaged: {_estimate_text(patch.resolution_by_task)}",
            "  unverified attempts count as not resolved",
        ]
        lines += [
            f"  resolution with seed {seed}: {_rate_text(found)}"
            for seed, found in patch.resolution_by_seed.items()
        ]
    if arm.diagnosis is not None:
        found = arm.diagnosis
        lines += [
            f"  diagnosis attempts {found.attempts}, {found.expecting_diagnosis} with a fault",
            f"  mechanism exact match {_rate_text(found.mechanism)}",
        ]
        lines += [
            f"  culprit hit at {rank} {_rate_text(hits)}"
            for rank, hits in found.culprit_hits.items()
        ]
        lines += [
            f"  abstention correct {_rate_text(found.abstention)}",
            f"  abstained with a fault {found.false_abstentions}, "
            f"diagnosed without one {found.false_diagnoses}",
        ]
    if arm.tool_attempts:
        lines.append(
            f"  valid tool calls {_rate_text(arm.tool_calls)}, from {arm.tool_attempts} attempts"
        )
    else:
        lines.append("  valid tool calls not measured: no attempt reported its tool calls")
    return lines


def render_text(arms: Sequence[ArmReport], comparison: Comparison | None = None) -> str:
    lines = [SANDBOX_NOTICE]
    for arm in arms:
        lines += _arm_lines(arm)
    if comparison is not None:
        lines += [
            f"paired difference, {comparison.first} minus {comparison.second}, "
            f"over the same {comparison.tasks} tasks",
            f"  resolution {_estimate_text(comparison.resolution)}",
            f"  regression {_estimate_text(comparison.regression)}",
            f"  mechanism exact match {_estimate_text(comparison.mechanism)}",
        ]
    return "\n".join(lines) + "\n"


def _rate_document(found: Rate) -> dict[str, object]:
    return {
        "successes": found.successes,
        "total": found.total,
        "value": found.value,
        "wilson_low": found.low,
        "wilson_high": found.high,
        "level": found.level,
    }


def _estimate_document(found: MeanEstimate | None) -> dict[str, object] | None:
    if found is None:
        return None
    interval = found.interval
    return {
        "items": found.items,
        "value": found.value,
        "low": None if interval is None else interval.low,
        "high": None if interval is None else interval.high,
        "level": None if interval is None else interval.level,
        "resamples": None if interval is None else interval.resamples,
        "reason": found.reason,
    }


def _arm_document(arm: ArmReport) -> dict[str, object]:
    patch, diagnosis = arm.patch, arm.diagnosis
    return {
        "name": arm.name,
        "tasks": arm.tasks,
        "seeds": list(arm.seeds),
        "missing_attempts": arm.missing,
        "patch": None
        if patch is None
        else {
            "attempts": patch.attempts,
            "outcomes": dict(patch.outcomes),
            "resolution": _rate_document(patch.resolution),
            "regression": _rate_document(patch.regression),
            "resolution_by_seed": {
                str(seed): _rate_document(found) for seed, found in patch.resolution_by_seed.items()
            },
            "resolution_by_task": _estimate_document(patch.resolution_by_task),
        },
        "diagnosis": None
        if diagnosis is None
        else {
            "attempts": diagnosis.attempts,
            "expecting_diagnosis": diagnosis.expecting_diagnosis,
            "mechanism": _rate_document(diagnosis.mechanism),
            "culprit_hits": {
                str(rank): _rate_document(found) for rank, found in diagnosis.culprit_hits.items()
            },
            "abstention": _rate_document(diagnosis.abstention),
            "false_abstentions": diagnosis.false_abstentions,
            "false_diagnoses": diagnosis.false_diagnoses,
        },
        "tool_calls": _rate_document(arm.tool_calls),
        "tool_attempts": arm.tool_attempts,
    }


def render_json(arms: Sequence[ArmReport], comparison: Comparison | None = None) -> str:
    document: dict[str, object] = {
        "executor": "LocalExecutor",
        "sandbox": False,
        "notice": SANDBOX_NOTICE,
        "arms": [_arm_document(arm) for arm in arms],
        "comparison": None
        if comparison is None
        else {
            "first": comparison.first,
            "second": comparison.second,
            "tasks": comparison.tasks,
            "resolution": _estimate_document(comparison.resolution),
            "regression": _estimate_document(comparison.regression),
            "mechanism": _estimate_document(comparison.mechanism),
        },
    }
    return json.dumps(document, indent=2, sort_keys=True) + "\n"
