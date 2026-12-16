import json
import math
from collections.abc import Mapping
from dataclasses import dataclass
from pathlib import Path
from typing import Any

import numpy as np

from .. import __version__
from ..manifest import InputSpec, Manifest
from ..pack import PackBuilder
from .alarms import AlarmSummary
from .dataset import Assignment, Dataset
from .labels import LabelRule
from .metrics import Confusion
from .train import Scores, SplitResult, TrainConfig, Trained

PACK_DIRECTORY = "pack"
REPORT_FILE = "report.json"
REPORT_SCHEMA = 1
NOT_AVAILABLE = "n/a"
FOOTNOTE = (
    f"{NOT_AVAILABLE}: the figure cannot be computed on that split, for instance when it has no "
    "window of one class or no event."
)


@dataclass(frozen=True)
class ModelIdentity:
    id: str
    domain: str
    tier: str
    license: str
    pack_name: str | None = None
    pack_version: str = "0.1.0"


def _number(value: float | None) -> float | None:
    if value is None or not math.isfinite(value):
        return None
    return float(value)


def _scores(scores: Scores) -> dict[str, Any]:
    return {"auc": _number(scores.auc), "average_precision": _number(scores.average_precision)}


def _confusion(counts: Confusion) -> dict[str, Any]:
    return {
        "true_positives": counts.true_positives,
        "false_positives": counts.false_positives,
        "true_negatives": counts.true_negatives,
        "false_negatives": counts.false_negatives,
        "recall": _number(counts.recall),
        "false_positive_rate": _number(counts.false_positive_rate),
        "precision": _number(counts.precision),
    }


def _alarms(summary: AlarmSummary) -> dict[str, Any]:
    return {
        "episodes": summary.episodes,
        "false_episodes": summary.false_episodes,
        "false_episodes_per_hour": _number(summary.false_episodes_per_hour),
        "negative_hours": _number(summary.negative_hours),
        "events": summary.events,
        "detected_events": summary.detected_events,
        "detection_rate": _number(summary.detection_rate),
        "median_delay_seconds": _number(summary.median_delay_seconds),
    }


def _split(result: SplitResult) -> dict[str, Any]:
    return {
        "runs": result.runs,
        "examples": result.examples,
        "positives": result.positives,
        "model": _scores(result.model),
        "baselines": {name: _scores(scores) for name, scores in result.baselines.items()},
        "at_warning": _confusion(result.at_warning),
        "at_critical": _confusion(result.at_critical),
        "alarms": _alarms(result.alarms),
    }


def build_report(
    trained: Trained,
    dataset: Dataset,
    assignment: Assignment,
    rule: LabelRule,
    identity: ModelIdentity,
    config: TrainConfig,
) -> dict[str, Any]:
    splits = {
        **dict.fromkeys(assignment.train, "train"),
        **dict.fromkeys(assignment.validation, "validation"),
        **dict.fromkeys(assignment.test, "test"),
    }
    return {
        "schema": REPORT_SCHEMA,
        "tool": f"sysora-ml {__version__}",
        "libraries": {"numpy": np.__version__},
        "model": {
            "id": identity.id,
            "domain": identity.domain,
            "tier": identity.tier,
            "window": trained.window,
            "interval_ms": trained.interval_ms,
            "features": [
                {
                    "series": feature.series,
                    "labels": dict(sorted(feature.labels.items())),
                    "mean": feature.mean,
                    "std": feature.std,
                }
                for feature in trained.features
            ],
            "hidden": list(config.mlp.hidden),
            "activation": config.mlp.activation,
            "parameters": trained.parameters,
            "thresholds": {
                "warning": trained.thresholds.warning,
                "critical": trained.thresholds.critical,
                "warning_rate": config.warning_rate,
                "critical_rate": config.critical_rate,
                "warning_floor": config.warning_floor,
                "critical_floor": config.critical_floor,
            },
        },
        "label_rule": rule.describe(),
        "data": {
            "hosts": dataset.hosts,
            "runs": [
                {
                    "name": stats.name,
                    "split": splits.get(stats.name),
                    "rounds": stats.rounds,
                    "windows_ready": stats.ready,
                    "unlabeled": stats.unlabeled,
                    "positives": stats.positives,
                    "negatives": stats.negatives,
                    "truncated": stats.truncated,
                }
                for stats in dataset.runs
            ],
        },
        "training": {
            "seed": config.mlp.seed,
            "learning_rate": config.mlp.learning_rate,
            "weight_decay": config.mlp.weight_decay,
            "batch_size": config.mlp.batch_size,
            "max_epochs": config.mlp.max_epochs,
            "patience": config.mlp.patience,
            "teacher_weight": config.teacher_weight,
            "teacher": dataset.teacher if config.teacher_weight > 0.0 else None,
            "epochs_run": len(trained.fit.epochs),
            "best_epoch": trained.fit.best_epoch,
            "stopped_early": trained.fit.stopped_early,
            "final_validation_loss": _number(
                trained.fit.epochs[-1].validation_loss if trained.fit.epochs else None
            ),
        },
        "results": {name: _split(result) for name, result in trained.results.items()},
        "warnings": list(trained.warnings),
    }


def source_of(trained: Trained, dataset: Dataset, config: TrainConfig) -> str:
    return (
        f"sysora-ml {__version__}, {len(dataset.runs)} runs at {trained.interval_ms / 1000:g} s, "
        f"window {trained.window}, seed {config.mlp.seed}"
        + (
            f", distilled from {dataset.teacher} with weight {config.teacher_weight:g}"
            if config.teacher_weight > 0.0 and dataset.teacher
            else ""
        )
    )


def write_outputs(
    directory: Path,
    trained: Trained,
    dataset: Dataset,
    report: Mapping[str, Any],
    identity: ModelIdentity,
    config: TrainConfig,
) -> Manifest:
    builder = PackBuilder(identity.pack_name or identity.id, identity.pack_version)
    builder.add(
        id=identity.id,
        tier=identity.tier,
        domain=identity.domain,
        network=trained.network,
        input=InputSpec(
            window=trained.window,
            features=trained.features,
            interval_ms=trained.interval_ms,
        ),
        thresholds=trained.thresholds,
        license=identity.license,
        source=source_of(trained, dataset, config),
    )
    manifest = builder.write(directory / PACK_DIRECTORY)
    (directory / REPORT_FILE).write_text(
        json.dumps(report, indent=2, sort_keys=False) + "\n", encoding="utf-8"
    )
    return manifest


def render_summary(report: Mapping[str, Any]) -> str:
    model = report["model"]
    training = report["training"]
    lines = [
        f"model {model['id']}  domain {model['domain']}  window {model['window']} x "
        f"{len(model['features'])} features at {model['interval_ms'] / 1000:g} s  "
        f"{model['parameters']} parameters",
        f"label: {report['label_rule']}",
        f"trained {training['epochs_run']} epochs, best {training['best_epoch']}"
        + (", stopped early" if training["stopped_early"] else ""),
        f"thresholds: warning {model['thresholds']['warning']:.6f}, "
        f"critical {model['thresholds']['critical']:.6f}",
        "",
        f"{'split':<11}{'runs':>5}{'windows':>9}{'positive':>9}{'AUC':>8}{'AP':>8}"
        f"{'recall':>8}{'false/h':>9}{'events':>8}{'delay s':>9}",
    ]
    rows = [_row(name, part) for name, part in report["results"].items()]
    lines += rows
    test = report["results"]["test"]
    for name, scores in test["baselines"].items():
        lines.append(f"baseline on test, {name}: AUC {_cell(scores['auc'])}")
    if any(NOT_AVAILABLE in row for row in rows):
        lines.append(FOOTNOTE)
    for warning in report["warnings"]:
        lines.append(f"warning: {warning}")
    return "\n".join(lines) + "\n"


def _row(name: str, part: Mapping[str, Any]) -> str:
    alarms = part["alarms"]
    events = f"{alarms['detected_events']}/{alarms['events']}"
    return (
        f"{name:<11}{part['runs']:>5}{part['examples']:>9}{part['positives']:>9}"
        f"{_cell(part['model']['auc']):>8}{_cell(part['model']['average_precision']):>8}"
        f"{_cell(part['at_warning']['recall']):>8}"
        f"{_cell(alarms['false_episodes_per_hour'], 2):>9}"
        f"{events:>8}{_cell(alarms['median_delay_seconds'], 1):>9}"
    )


def _cell(value: float | None, digits: int = 3) -> str:
    return NOT_AVAILABLE if value is None else f"{value:.{digits}f}"
