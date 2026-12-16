import argparse
import json
import sys
import tomllib
from collections.abc import Sequence
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Any

from .evaluation.timeline import TimelineError
from .evaluation.trace import TraceError
from .pack import verify
from .safetensors_io import SafetensorsError, loads
from .training.alarms import summarize_alarms
from .training.dataset import DatasetError, Example, build_dataset
from .training.labels import DuringFaults, LabelError
from .training.runs import RunError, discover_runs
from .training.windows import FeatureKey, WindowError

USAGE_ERROR = 2
CLIP = 10.0
MANIFEST_FILE = "manifest.toml"
DEFAULT_THRESHOLDS = (0.5, 0.7, 0.9, 0.95, 0.97, 0.98, 0.99, 0.995, 0.998, 0.999)
NUMPY_MISSING = (
    "the sweep needs numpy: "
    "install it with  uv sync --extra train  in the ml directory of the repository"
)


class SweepError(ValueError):
    pass


@dataclass(frozen=True)
class PackModel:
    id: str
    domain: str
    window: int
    interval_ms: int | None
    features: tuple[FeatureKey, ...]
    means: tuple[float, ...]
    stds: tuple[float, ...]
    activations: tuple[str, ...]
    file: str


@dataclass(frozen=True)
class Row:
    threshold: float
    events: int
    detected: int
    median_delay_seconds: float | None
    episodes: int
    false_episodes: int
    false_episodes_per_hour: float | None


def read_model(pack: Path, model_id: str) -> PackModel:
    problems = verify(pack)
    if problems:
        raise SweepError("; ".join(f"{p.model or pack}: {p.message}" for p in problems))
    document = tomllib.loads((pack / MANIFEST_FILE).read_text(encoding="utf-8"))
    for entry in document.get("model", []):
        if entry.get("id") != model_id:
            continue
        model_input = entry["input"]
        features = model_input["features"]
        return PackModel(
            id=model_id,
            domain=str(entry["domain"]),
            window=int(model_input["window"]),
            interval_ms=model_input.get("interval_ms"),
            features=tuple(FeatureKey.of(f["series"], f.get("labels")) for f in features),
            means=tuple(float(f["mean"]) for f in features),
            stds=tuple(float(f["std"]) for f in features),
            activations=tuple(entry["activations"]),
            file=str(entry["file"]),
        )
    raise SweepError(f"{pack} has no model {model_id!r}")


def score(pack: Path, model: PackModel, examples: Sequence[Example]) -> list[float]:
    import numpy as np  # noqa: PLC0415

    tensors = loads((pack / model.file).read_bytes())
    raw = np.array([example.windows for example in examples], dtype=np.float64)
    means = np.array(model.means, dtype=np.float64)[None, :, None]
    stds = np.array(model.stds, dtype=np.float64)[None, :, None]
    current = np.clip((raw - means) / stds, -CLIP, CLIP).reshape(len(raw), -1)
    for index, activation in enumerate(model.activations):
        weight = tensors[f"layers.{index}.weight"]
        bias = tensors[f"layers.{index}.bias"]
        matrix = np.array(weight.values, dtype=np.float64).reshape(weight.shape)
        current = current @ matrix.T + np.array(bias.values, dtype=np.float64)
        if activation == "relu":
            current = np.maximum(current, 0.0)
        elif activation == "tanh":
            current = np.tanh(current)
        elif activation == "sigmoid":
            current = 1.0 / (1.0 + np.exp(-current))
        elif activation != "identity":
            raise SweepError(f"unknown activation {activation!r}")
    return [float(value) for value in current[:, 0]]


def sweep(
    examples: Sequence[Example],
    scores: Sequence[float],
    interval_ms: int,
    thresholds: Sequence[float],
) -> list[Row]:
    rows = []
    for threshold in thresholds:
        summary = summarize_alarms(examples, scores, threshold, interval_ms)
        rows.append(
            Row(
                threshold=threshold,
                events=summary.events,
                detected=summary.detected_events,
                median_delay_seconds=summary.median_delay_seconds,
                episodes=summary.episodes,
                false_episodes=summary.false_episodes,
                false_episodes_per_hour=summary.false_episodes_per_hour,
            )
        )
    return rows


def render(model: PackModel, runs: int, examples: Sequence[Example], rows: Sequence[Row]) -> str:
    positives = sum(1 for example in examples if example.positive)
    lines = [
        f"model {model.id}  window {model.window}  {runs} runs  {len(examples)} windows  "
        f"{positives} positive",
        "alarm rule: raised after 2 windows at or above the threshold, cleared after 3 below",
        "",
        f"{'threshold':>9}  {'events':>9}  {'median delay s':>14}  {'episodes':>8}  "
        f"{'false':>5}  {'false/h':>7}",
    ]
    for row in rows:
        delay = "-" if row.median_delay_seconds is None else f"{row.median_delay_seconds:.0f}"
        rate = "-" if row.false_episodes_per_hour is None else f"{row.false_episodes_per_hour:.2f}"
        lines.append(
            f"{row.threshold:>9g}  {f'{row.detected}/{row.events}':>9}  {delay:>14}  "
            f"{row.episodes:>8}  {row.false_episodes:>5}  {rate:>7}"
        )
    return "\n".join(lines) + "\n"


def arguments() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(add_help=False)
    parser.add_argument("--pack", type=Path, required=True, metavar="DIR", help="a model pack")
    parser.add_argument("--model", required=True, metavar="ID", help="the model id in the pack")
    parser.add_argument(
        "--runs",
        type=Path,
        required=True,
        metavar="DIR",
        help="a directory whose subdirectories are runs, each with a trace.jsonl and a "
        "timeline.toml",
    )
    parser.add_argument(
        "--run",
        action="append",
        metavar="NAME",
        help="only this run of --runs; repeatable (every run by default)",
    )
    parser.add_argument(
        "--fault-domain",
        action="append",
        metavar="DOMAIN",
        help="a domain of the timeline whose faults count (the model domain by default)",
    )
    parser.add_argument(
        "--threshold",
        type=float,
        action="append",
        help="a threshold to try; repeatable "
        f"({', '.join(f'{value:g}' for value in DEFAULT_THRESHOLDS)})",
    )
    parser.add_argument("--format", choices=("text", "json"), default="text")
    return parser


def _examples(options: argparse.Namespace, model: PackModel) -> tuple[int, list[Example], int]:
    runs = discover_runs(options.runs)
    if options.run:
        wanted = set(options.run)
        missing = sorted(wanted - {run.name for run in runs})
        if missing:
            raise SweepError(f"{options.runs} has no run {', '.join(missing)}")
        runs = [run for run in runs if run.name in wanted]
    rule = DuringFaults(frozenset(options.fault_domain or [model.domain]))
    dataset = build_dataset(runs, model.features, window=model.window, rule=rule)
    if model.interval_ms is not None and dataset.interval_ms != model.interval_ms:
        raise SweepError(
            f"the runs were recorded every {dataset.interval_ms} ms and the model reads "
            f"readings {model.interval_ms} ms apart"
        )
    if not dataset.examples:
        raise SweepError("the runs give no labeled window")
    return len(runs), list(dataset.examples), dataset.interval_ms


def run(options: argparse.Namespace) -> int:
    thresholds = tuple(options.threshold) if options.threshold else DEFAULT_THRESHOLDS
    try:
        if any(not 0 < value <= 1 for value in thresholds):
            raise SweepError("every --threshold must be above 0 and at most 1")
        model = read_model(options.pack, options.model)
        count, examples, interval_ms = _examples(options, model)
        scores = score(options.pack, model, examples)
    except ImportError:
        sys.stderr.write(f"error: {NUMPY_MISSING}\n")
        return USAGE_ERROR
    except (
        SweepError,
        RunError,
        DatasetError,
        LabelError,
        WindowError,
        TraceError,
        TimelineError,
        SafetensorsError,
        tomllib.TOMLDecodeError,
        KeyError,
        OSError,
    ) as error:
        sys.stderr.write(f"error: {error}\n")
        return USAGE_ERROR
    rows = sweep(examples, scores, interval_ms, thresholds)
    if options.format == "json":
        document: dict[str, Any] = {
            "model": model.id,
            "runs": count,
            "windows": len(examples),
            "rows": [asdict(row) for row in rows],
        }
        sys.stdout.write(json.dumps(document, indent=2) + "\n")
    else:
        sys.stdout.write(render(model, count, examples, rows))
    return 0
