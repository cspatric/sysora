from collections.abc import Mapping, Sequence

from ..evaluation.metrics import (
    RunScore,
    Statistic,
    estimate,
    false_alarms_per_day,
    median_delay_seconds,
    precision,
    recall,
)
from ..evaluation.operating import (
    TOLERANCE,
    RunInput,
    at_recall,
    build_curve,
    candidate_thresholds,
    single_point,
)
from ..evaluation.protocol import evaluate_family
from ..evaluation.stability import Flapping, opens_per_hour, reopens_per_hour
from ..evaluation.summary import Measure, estimate_items
from .cells import Document, estimate_json, unavailable
from .load import Evidence, Loaded
from .options import Options

Evidences = Mapping[str, Mapping[str, Evidence]]
UNSPECIFIED = "unspecified"
COVERED = "the faults cover the whole trace"


def detector_row(
    identifier: str, name: str, items: Sequence[Evidence], options: Options
) -> Document:
    scores = [item.score for item in items]
    flaps = [item.flapping for item in items]

    def measure(statistic: Statistic, missing: str) -> Document:
        return estimate_json(
            estimate(
                scores, statistic, resamples=options.resamples, seed=options.seed, missing=missing
            )
        )

    def flap(statistic: Measure[Flapping]) -> Document:
        return estimate_json(
            estimate_items(
                flaps, statistic, resamples=options.resamples, seed=options.seed, missing=COVERED
            )
        )

    known = all(item.closes is not None for item in flaps)
    return {
        "id": identifier,
        "name": name,
        "runs": len(scores),
        "faults": sum(score.faults for score in scores),
        "detected": sum(score.detected for score in scores),
        "alerts": sum(score.alerts for score in scores),
        "relevant": sum(score.relevant for score in scores),
        "unattributed": sum(score.unattributed for score in scores),
        "spurious": sum(score.spurious for score in scores),
        "known": sum(score.known for score in scores),
        "fault_free_hours": sum(item.hours for item in flaps),
        "recall": measure(recall, "the timelines have no faults"),
        "precision": measure(precision, "the detector raised no alerts"),
        "false_alarms_per_day": measure(false_alarms_per_day, COVERED),
        "median_delay_seconds": measure(median_delay_seconds, "no fault was detected"),
        "opens_per_hour": flap(opens_per_hour),
        "reopens_per_hour": flap(reopens_per_hour),
        "closes": sum(item.closes or 0 for item in flaps) if known else None,
    }


def _mechanisms(loaded: Sequence[Loaded]) -> dict[str, dict[str, str]]:
    return {
        item.run.name: {fault.id: fault.mechanism or UNSPECIFIED for fault in item.timeline.faults}
        for item in loaded
    }


def restrict(score: RunScore, mechanism_of: Mapping[str, str], mechanism: str) -> RunScore | None:
    outcomes = tuple(item for item in score.outcomes if mechanism_of.get(item.fault) == mechanism)
    if not outcomes:
        return None
    return RunScore(
        faults=len(outcomes),
        detected=sum(1 for item in outcomes if item.detected),
        alerts=0,
        relevant=0,
        unattributed=0,
        spurious=0,
        known=0,
        fault_free_ms=0,
        delays_ms=tuple(item.delay_ms for item in outcomes if item.delay_ms is not None),
        outcomes=outcomes,
    )


def detection_section(
    ids: Sequence[str],
    names: Mapping[str, str],
    evidence: Evidences,
    options: Options,
    only: Sequence[str] | None = None,
) -> list[Document]:
    rows = []
    for identifier in ids:
        items = [item for run, item in evidence[identifier].items() if only is None or run in only]
        rows.append(detector_row(identifier, names[identifier], items, options))
    return rows


def mechanism_section(
    ids: Sequence[str],
    names: Mapping[str, str],
    loaded: Sequence[Loaded],
    evidence: Evidences,
    options: Options,
) -> list[Document]:
    by_run = _mechanisms(loaded)
    classes = sorted({mechanism for table in by_run.values() for mechanism in table.values()})
    sections = []
    for mechanism in classes:
        rows = []
        for identifier in ids:
            restricted = [
                part
                for run, item in evidence[identifier].items()
                if (part := restrict(item.score, by_run[run], mechanism)) is not None
            ]
            rows.append(
                {
                    "id": identifier,
                    "name": names[identifier],
                    "runs": len(restricted),
                    "faults": sum(part.faults for part in restricted),
                    "detected": sum(part.detected for part in restricted),
                    "recall": estimate_json(
                        estimate(
                            restricted,
                            recall,
                            resamples=options.resamples,
                            seed=options.seed,
                            missing="the runs have no fault of this class",
                        )
                    ),
                    "median_delay_seconds": estimate_json(
                        estimate(
                            restricted,
                            median_delay_seconds,
                            resamples=options.resamples,
                            seed=options.seed,
                            missing="no fault of this class was detected",
                        )
                    ),
                }
            )
        sections.append({"mechanism": mechanism, "rows": rows})
    return sections


def _sweep(
    identifier: str,
    name: str,
    inputs: Sequence[RunInput],
    targets: Sequence[tuple[float, str]],
    options: Options,
) -> Document:
    curve = build_curve(inputs, candidate_thresholds(inputs))
    points = []
    for target, label in targets:
        found = at_recall(curve, target, resamples=options.resamples, seed=options.seed)
        points.append(
            {
                "target": target,
                "label": label,
                "reached": found.reached,
                "threshold": found.threshold,
                "recall": found.recall,
                "best_recall": found.best_recall,
                "false_alarms_per_day": estimate_json(found.false_alarms_per_day),
                "reason": found.reason,
            }
        )
    return {
        "id": identifier,
        "name": name,
        "kind": "sweep",
        "runs": len(inputs),
        "thresholds": len(curve.thresholds),
        "points": points,
    }


def _single(
    identifier: str,
    name: str,
    scores: Sequence[RunScore],
    targets: Sequence[tuple[float, str]],
    options: Options,
) -> Document:
    reference = single_point(scores)
    measured = estimate_json(
        estimate(
            scores,
            false_alarms_per_day,
            resamples=options.resamples,
            seed=options.seed,
            missing=COVERED,
        )
    )
    points = []
    for target, label in targets:
        reached = reference.recall is not None and reference.recall >= target - TOLERANCE
        if reached:
            reason = None
        elif reference.recall is None:
            reason = "the timelines have no faults"
        else:
            reason = (
                f"recall not reachable: the only operating point has recall {reference.recall:.3f}"
            )
        points.append(
            {
                "target": target,
                "label": label,
                "reached": reached,
                "threshold": None,
                "recall": reference.recall,
                "best_recall": reference.recall,
                "false_alarms_per_day": measured if reached else unavailable(reason or ""),
                "reason": reason,
            }
        )
    return {
        "id": identifier,
        "name": name,
        "kind": "single",
        "runs": len(scores),
        "label": reference.label,
        "points": points,
    }


def operating_section(
    ids: Sequence[str],
    names: Mapping[str, str],
    loaded: Sequence[Loaded],
    evidence: Evidences,
    options: Options,
) -> Document:
    targets: list[tuple[float, str]] = [(value, f"recall {value:.2f}") for value in options.recalls]
    if "b0" in evidence:
        reference = single_point([item.score for item in evidence["b0"].values()])
        if reference.recall:
            targets.append((reference.recall, f"the recall of B0, {reference.recall:.3f}"))
    by_name = {item.run.name: item for item in loaded}
    rows: list[Document] = []
    for identifier in ids:
        if identifier == "b0":
            rows.append(
                _single(
                    identifier,
                    names[identifier],
                    [item.score for item in evidence[identifier].values()],
                    targets,
                    options,
                )
            )
            continue
        inputs = [
            RunInput(
                item.table,
                by_name[run].span,
                by_name[run].timeline.faults,
                by_name[run].timeline.conditions,
            )
            for run, item in evidence[identifier].items()
            if item.table is not None
        ]
        if not inputs or len(inputs) != len(evidence[identifier]):
            rows.append(
                {
                    "id": identifier,
                    "name": names[identifier],
                    "kind": "none",
                    "label": "no threshold to sweep: this detector gives alerts and no scores",
                }
            )
        else:
            rows.append(_sweep(identifier, names[identifier], inputs, targets, options))
    return {"targets": [label for _, label in targets], "rows": rows}


def comparison_section(evidence: Evidences, names: Mapping[str, str], options: Options) -> Document:
    scores = {
        identifier: {run: item.score for run, item in items.items()}
        for identifier, items in evidence.items()
    }
    outcomes = evaluate_family(
        options.family,
        scores,
        resamples=options.resamples,
        permutations=options.permutations,
        seed=options.seed,
    )
    family = options.family
    return {
        "family": {
            "name": family.name,
            "alpha": family.alpha,
            "size": len(family.comparisons),
            "digest": family.digest(),
        },
        "outcomes": [
            {
                "first": item.comparison.first,
                "second": item.comparison.second,
                "first_name": names.get(item.comparison.first, item.comparison.first),
                "second_name": names.get(item.comparison.second, item.comparison.second),
                "metric": item.comparison.metric,
                "difference": estimate_json(item.difference),
                "p_value": item.test.p_value,
                "method": item.test.method,
                "reason": item.test.reason,
                "holm_adjusted": item.adjusted.adjusted,
                "reject": item.adjusted.reject,
            }
            for item in outcomes
        ],
    }
