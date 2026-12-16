import math
from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field

import numpy as np

from ..manifest import Feature, Thresholds
from ..network import Layer, Network
from .alarms import AlarmSummary, summarize_alarms
from .dataset import Assignment, Dataset, Example, check_split, select
from .metrics import Confusion, average_precision, choose_thresholds, confusion, roc_auc
from .mlp import Fit, Matrix, Mlp, MlpConfig, fit
from .windows import FeatureKey

CLIP = 10.0
MIN_STD = 1e-9
MARGIN = 0.01
CHANCE = 0.5
FEW_RUNS = 5
FEW_EVENTS = 5
SPLITS = ("train", "validation", "test")


class TrainError(ValueError):
    pass


@dataclass(frozen=True)
class TrainConfig:
    mlp: MlpConfig = field(default_factory=MlpConfig)
    warning_rate: float = 0.01
    critical_rate: float = 0.001
    warning_floor: float = 0.5
    critical_floor: float = 0.9
    baseline_feature: int = 0
    teacher_weight: float = 0.0


@dataclass(frozen=True)
class Scores:
    auc: float | None
    average_precision: float | None


@dataclass(frozen=True)
class SplitResult:
    runs: int
    examples: int
    positives: int
    model: Scores
    baselines: Mapping[str, Scores]
    at_warning: Confusion
    at_critical: Confusion
    alarms: AlarmSummary


@dataclass(frozen=True)
class Trained:
    features: tuple[Feature, ...]
    window: int
    interval_ms: int
    network: Network
    thresholds: Thresholds
    fit: Fit
    parameters: int
    results: Mapping[str, SplitResult]
    warnings: tuple[str, ...]


def _raw(examples: Sequence[Example], features: int, window: int) -> Matrix:
    if not examples:
        return np.empty((0, features, window), dtype=np.float64)
    return np.array([example.windows for example in examples], dtype=np.float64)


def fit_normalization(
    examples: Sequence[Example], features: Sequence[FeatureKey], window: int
) -> tuple[Feature, ...]:
    raw = _raw(examples, len(features), window)
    fitted: list[Feature] = []
    for index, key in enumerate(features):
        values = raw[:, index, :]
        mean = float(values.mean())
        std = float(values.std())
        if not (math.isfinite(mean) and math.isfinite(std)) or std < MIN_STD:
            raise TrainError(
                f"{key.render()} does not vary in the training data, so it cannot be "
                "normalized; leave it out of the features"
            )
        fitted.append(Feature(series=key.series, mean=mean, std=std, labels=dict(key.labels)))
    return tuple(fitted)


def normalize(raw: Matrix, features: Sequence[Feature]) -> Matrix:
    means = np.array([feature.mean for feature in features], dtype=np.float64)[None, :, None]
    stds = np.array([feature.std for feature in features], dtype=np.float64)[None, :, None]
    scaled = np.clip((raw - means) / stds, -CLIP, CLIP)
    return np.asarray(scaled.reshape(len(raw), -1), dtype=np.float64)


def _labels(examples: Sequence[Example]) -> Matrix:
    return np.array([1.0 if example.positive else 0.0 for example in examples], dtype=np.float64)


def _teacher_targets(examples: Sequence[Example]) -> Matrix:
    missing = sorted({example.run for example in examples if example.teacher is None})
    if missing:
        shown = ", ".join(missing[:5]) + (" and more" if len(missing) > 5 else "")  # noqa: PLR2004
        raise TrainError(
            f"a teacher weight needs a teacher score for every training window, and these runs "
            f"lack some: {shown}. Run sysora-ml teach on them with a context no longer than the "
            "history before their first window"
        )
    return np.array([example.teacher for example in examples], dtype=np.float64)


def _baseline_scores(raw: Matrix, feature: int) -> dict[str, Matrix]:
    series = raw[:, feature, :]
    last = series[:, -1]
    steps = np.arange(series.shape[1], dtype=np.float64)
    centered = steps - steps.mean()
    spread = float((centered * centered).sum())
    slope = (series * centered).sum(axis=1) / spread if spread > 0 else np.zeros(len(series))
    return {
        "last value": np.asarray(last, dtype=np.float64),
        "trend extended over one window": np.asarray(
            last + slope * series.shape[1], dtype=np.float64
        ),
    }


def _scores(values: Sequence[float], labels: Sequence[bool]) -> Scores:
    return Scores(roc_auc(values, labels), average_precision(values, labels))


def _network(model: Mlp) -> Network:
    layers: list[Layer] = []
    last = len(model.weights) - 1
    for index, (weight, bias) in enumerate(zip(model.weights, model.biases, strict=True)):
        activation = "sigmoid" if index == last else model.config.activation
        rows = tuple(tuple(float(np.float32(value)) for value in row) for row in weight)
        layers.append(Layer(rows, tuple(float(np.float32(value)) for value in bias), activation))
    return Network(tuple(layers))


def _round_to_float32(model: Mlp) -> None:
    model.weights = [weight.astype(np.float32).astype(np.float64) for weight in model.weights]
    model.biases = [bias.astype(np.float32).astype(np.float64) for bias in model.biases]


def _warnings(dataset: Dataset, results: Mapping[str, SplitResult]) -> tuple[str, ...]:
    messages = [
        f"The model is only valid at an interval of {dataset.interval_ms / 1000:g} s, the one of "
        "the training data. The manifest records it, and an agent that samples at another interval "
        "rejects the model."
    ]
    if dataset.hosts is not None and dataset.hosts < FEW_RUNS:
        messages.append(
            f"The data comes from {dataset.hosts} host(s). Nothing here shows that the model "
            "carries over to another host."
        )
    for name in ("validation", "test"):
        part = results[name]
        if part.runs < FEW_RUNS:
            messages.append(
                f"The {name} split has {part.runs} run(s), which is too few to give an interval "
                "for any figure in the report."
            )
        if part.alarms.events < FEW_EVENTS:
            messages.append(
                f"The {name} split has {part.alarms.events} event(s), so the detection rate "
                "rests on very few cases."
            )
    test = results["test"]
    best = max((item.auc for item in test.baselines.values() if item.auc is not None), default=None)
    if test.model.auc is not None and best is not None and test.model.auc <= best + MARGIN:
        messages.append(
            f"On the test split the model (AUC {test.model.auc:.3f}) does not beat the best "
            f"baseline (AUC {best:.3f}) by more than {MARGIN:g}. A model that does not beat a "
            "threshold or a trend should not be shipped."
        )
    return tuple(messages)


@dataclass(frozen=True)
class _Setup:
    dataset: Dataset
    model: Mlp
    features: tuple[Feature, ...]
    thresholds: Thresholds
    directions: Mapping[str, float]
    baseline_feature: int


def _split_result(setup: _Setup, runs: int, examples: Sequence[Example]) -> SplitResult:
    raw = _raw(examples, len(setup.features), setup.dataset.window)
    labels = [example.positive for example in examples]
    scores = setup.model.predict(normalize(raw, setup.features)).tolist()
    baselines = {
        label: _scores((setup.directions[label] * values).tolist(), labels)
        for label, values in _baseline_scores(raw, setup.baseline_feature).items()
    }
    thresholds = setup.thresholds
    return SplitResult(
        runs=runs,
        examples=len(examples),
        positives=sum(labels),
        model=_scores(scores, labels),
        baselines=baselines,
        at_warning=confusion(scores, labels, thresholds.warning),
        at_critical=confusion(scores, labels, thresholds.critical),
        alarms=summarize_alarms(examples, scores, thresholds.warning, setup.dataset.interval_ms),
    )


def train(
    dataset: Dataset,
    assignment: Assignment,
    config: TrainConfig | None = None,
) -> Trained:
    config = config or TrainConfig()
    if not 0 <= config.baseline_feature < len(dataset.features):
        raise TrainError("the baseline feature must be the position of one of the features")
    parts = {
        "train": select(dataset, assignment.train),
        "validation": select(dataset, assignment.validation),
        "test": select(dataset, assignment.test),
    }
    for name in SPLITS:
        check_split(name, parts[name])
    features = fit_normalization(parts["train"], dataset.features, dataset.window)
    model = Mlp(dataset.window * len(features), config.mlp)
    train_raw = _raw(parts["train"], len(features), dataset.window)
    validation_raw = _raw(parts["validation"], len(features), dataset.window)
    soft = _teacher_targets(parts["train"]) if config.teacher_weight > 0.0 else None
    outcome = fit(
        model,
        normalize(train_raw, features),
        _labels(parts["train"]),
        normalize(validation_raw, features),
        _labels(parts["validation"]),
        soft_targets=soft,
        teacher_weight=config.teacher_weight,
    )
    _round_to_float32(model)
    validation_labels = [example.positive for example in parts["validation"]]
    validation_scores = model.predict(normalize(validation_raw, features)).tolist()
    negatives = [
        score
        for score, label in zip(validation_scores, validation_labels, strict=True)
        if not label
    ]
    thresholds = choose_thresholds(
        negatives,
        config.warning_rate,
        config.critical_rate,
        warning_floor=config.warning_floor,
        critical_floor=config.critical_floor,
    )
    train_labels = [example.positive for example in parts["train"]]
    directions = {}
    for label, values in _baseline_scores(train_raw, config.baseline_feature).items():
        auc = roc_auc(values.tolist(), train_labels)
        directions[label] = -1.0 if auc is not None and auc < CHANCE else 1.0
    setup = _Setup(dataset, model, features, thresholds, directions, config.baseline_feature)
    counts = {
        "train": len(assignment.train),
        "validation": len(assignment.validation),
        "test": len(assignment.test),
    }
    results = {name: _split_result(setup, counts[name], parts[name]) for name in SPLITS}
    parameters = sum(weight.size for weight in model.weights) + sum(
        bias.size for bias in model.biases
    )
    return Trained(
        features=features,
        window=dataset.window,
        interval_ms=dataset.interval_ms,
        network=_network(model),
        thresholds=thresholds,
        fit=outcome,
        parameters=int(parameters),
        results=results,
        warnings=_warnings(dataset, results),
    )
