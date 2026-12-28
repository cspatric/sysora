import tempfile
from collections.abc import Mapping, Sequence
from pathlib import Path

from ..evaluation.alerts import Alert
from ..evaluation.detectors import Detector
from ..evaluation.metrics import (
    RunScore,
    Statistic,
    estimate,
    false_alarms_per_day,
    precision,
    recall,
    score_run,
)
from ..evaluation.perturb import Perturbation, default_perturbations
from ..evaluation.trace_writer import write_trace
from .cells import Document, estimate_json
from .errors import BenchError
from .load import Evidence, Loaded
from .options import Options
from .replay import replay_alerts

ORACLE_ID = "b7"
NO_BINARY = "B0 not run: no agent binary given, pass one with --sysora"
ORACLE = "the oracle is unchanged: it reads the timeline and not the trace"


def _row(
    identifier: str,
    name: str,
    scores: Sequence[RunScore],
    reference: Sequence[RunScore] | None,
    options: Options,
) -> Document:
    def measure(statistic: Statistic, missing: str) -> Document:
        return estimate_json(
            estimate(
                scores, statistic, resamples=options.resamples, seed=options.seed, missing=missing
            )
        )

    row: Document = {
        "id": identifier,
        "name": name,
        "recall": measure(recall, "the timelines have no faults"),
        "precision": measure(precision, "the detector raised no alerts"),
        "false_alarms_per_day": measure(false_alarms_per_day, "the faults cover the whole trace"),
        "recall_change": None,
        "false_alarms_change": None,
    }
    if reference is not None:
        before, after = recall(reference), recall(scores)
        row["recall_change"] = None if before is None or after is None else after - before
        base, now = false_alarms_per_day(reference), false_alarms_per_day(scores)
        row["false_alarms_change"] = None if base is None or now is None else now - base
    return row


def _b0_alerts(item: Loaded, perturbed: Path, options: Options) -> tuple[Alert, ...]:
    if options.sysora is None:
        raise BenchError(NO_BINARY)
    if not item.run.config.is_file():
        raise BenchError(f"run {item.run.name} has no sysora.toml to replay the trace with")
    return replay_alerts(options.sysora, item.run.config, perturbed, options.timeout)


def _perturbed_scores(
    perturbation: Perturbation,
    loaded: Sequence[Loaded],
    detectors: Sequence[Detector],
    options: Options,
) -> dict[str, list[RunScore]]:
    scores: dict[str, list[RunScore]] = {detector.id: [] for detector in detectors}
    if options.sysora is not None:
        scores["b0"] = []
    with tempfile.TemporaryDirectory(prefix="sysora-perturbed-") as scratch:
        for item in loaded:
            trace = perturbation.apply(item.trace)
            faults, conditions = item.timeline.faults, item.timeline.conditions
            for detector in detectors:
                alerts = detector.alerts(trace, item.timeline)
                scores[detector.id].append(score_run(item.span, faults, alerts, conditions))
            if options.sysora is not None:
                path = Path(scratch) / "perturbed.jsonl"
                write_trace(trace, path)
                alerts = _b0_alerts(item, path, options)
                scores["b0"].append(score_run(item.span, faults, alerts, conditions))
    return scores


def robustness_section(
    loaded: Sequence[Loaded],
    detectors: Sequence[Detector],
    names: Mapping[str, str],
    evidence: Mapping[str, Mapping[str, Evidence]],
    options: Options,
) -> Document:
    if not options.robustness:
        return {"requested": False, "reason": "not requested, pass --robustness"}
    references = {
        identifier: [item.score for item in items.values()]
        for identifier, items in evidence.items()
        if identifier != ORACLE_ID
    }
    judged = [detector for detector in detectors if detector.id != ORACLE_ID]
    unperturbed = [
        _row(identifier, names[identifier], references[identifier], None, options)
        for identifier in references
    ]
    conditions: list[Document] = [{"name": "no perturbation", "kind": "none", "rows": unperturbed}]
    for perturbation in default_perturbations(options.seed):
        scores = _perturbed_scores(perturbation, loaded, judged, options)
        rows = [
            _row(identifier, names[identifier], found, references.get(identifier), options)
            for identifier, found in scores.items()
        ]
        conditions.append({"name": perturbation.name, "kind": perturbation.kind, "rows": rows})
    return {
        "requested": True,
        "conditions": conditions,
        "b0": {
            "run": options.sysora is not None,
            "reason": None if options.sysora is not None else NO_BINARY,
        },
        "oracle": ORACLE,
    }
