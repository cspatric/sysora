from array import array
from collections import deque
from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field
from statistics import NormalDist
from typing import Protocol

from .alerts import Alert
from .calibration import Coverage, coverage_of_counts
from .detectors import Detector
from .metrics import EvaluationError
from .readings import DEFAULT_EXCLUDED_METRICS, ReadingStream, minimum_scale
from .scores import Channel, Gating, Identity, ScoreTable, Source
from .timeline import Timeline
from .trace import Series, Trace

OBSERVER = "baseline"
RULE = "baseline.forecast_residual"
NOT_RUN = "not run: model not available on this host"


class ForecastModel(Protocol):
    def forecast(
        self, history: Sequence[float], horizon: int, quantiles: Sequence[float]
    ) -> Mapping[float, Sequence[float]]: ...


@dataclass(frozen=True)
class ForecastConfig:
    context: int = 256
    min_history: int = 64
    horizon: int = 8
    level: float = 0.8
    threshold: float = 6.0
    persistence: int = 3
    recovery: int = 6
    exclude_metrics: frozenset[str] = DEFAULT_EXCLUDED_METRICS
    exclude_prefixes: tuple[str, ...] = ()

    def __post_init__(self) -> None:
        if self.horizon < 1 or self.min_history < 1 or self.context < self.min_history:
            raise ValueError("the horizon is positive and the context holds the minimum history")
        if not 0 < self.level < 1:
            raise ValueError("the level of the interval is a share between 0 and 1")
        Gating(self.threshold, self.persistence, self.recovery)

    @property
    def quantiles(self) -> tuple[float, float, float]:
        return (0.5 - self.level / 2, 0.5, 0.5 + self.level / 2)


@dataclass(frozen=True)
class ForecastRun:
    table: ScoreTable
    coverage: Coverage

    def alerts(self) -> tuple[Alert, ...]:
        return self.table.alerts()


@dataclass
class _Track:
    history: deque[float]
    times: "array[int]" = field(default_factory=lambda: array("q"))
    scores: "array[float]" = field(default_factory=lambda: array("d"))
    plan: tuple[Sequence[float], Sequence[float], Sequence[float]] | None = None
    step: int = 0


def _plan(
    model: ForecastModel, track: _Track, config: ForecastConfig
) -> tuple[Sequence[float], Sequence[float], Sequence[float]]:
    quantiles = config.quantiles
    answer = model.forecast(list(track.history), config.horizon, quantiles)
    parts = []
    for quantile in quantiles:
        values = answer.get(quantile)
        if values is None or len(values) < config.horizon:
            raise EvaluationError(
                f"the forecast model gave no usable values for the quantile {quantile}"
            )
        parts.append(values)
    low, middle, high = parts
    if any(first > second for first, second in zip(low[: config.horizon], high, strict=False)):
        raise EvaluationError("the forecast model returned quantiles that cross")
    return low, middle, high


def forecast_table(
    trace: Trace, model: ForecastModel, config: ForecastConfig | None = None
) -> ForecastRun:
    config = config or ForecastConfig()
    spread = NormalDist().inv_cdf(0.5 + config.level / 2)
    tracks: dict[Series, _Track] = {}
    judged: set[Series] = set()
    count = covered = total = 0
    stream = ReadingStream(trace, config.exclude_metrics, config.exclude_prefixes)
    for reading in stream:
        count += 1
        track = tracks.setdefault(reading.series, _Track(deque(maxlen=config.context)))
        if len(track.history) >= config.min_history:
            if track.plan is None or track.step >= config.horizon:
                track.plan = _plan(model, track, config)
                track.step = 0
            low, middle, high = track.plan
            scale = max(
                (high[track.step] - low[track.step]) / (2 * spread), minimum_scale(reading.series)
            )
            judged.add(reading.series)
            track.times.append(reading.at)
            track.scores.append(abs(reading.value - middle[track.step]) / scale)
            total += 1
            covered += 1 if low[track.step] <= reading.value <= high[track.step] else 0
            track.step += 1
        track.history.append(reading.value)
    channels = tuple(
        Channel(Source.of(series), track.times, track.scores)
        for series, track in tracks.items()
        if len(track.scores)
    )
    table = ScoreTable(
        identity=Identity(OBSERVER, RULE),
        gating=Gating(config.threshold, config.persistence, config.recovery),
        channels=channels,
        series=len(stream.seen),
        judged=len(judged),
        readings=count,
        excluded=len(stream.excluded),
        notes=(
            f"B4 forecast {config.horizon} readings ahead from up to {config.context} readings, "
            f"interval of {config.level:.0%}",
        ),
    )
    return ForecastRun(table, coverage_of_counts(covered, total, config.level))


def forecast_detector(
    model: ForecastModel,
    config: ForecastConfig | None = None,
    *,
    identifier: str = "b4",
    name: str = "pretrained forecaster, zero-shot",
) -> Detector:
    settings = config or ForecastConfig()

    def table(trace: Trace) -> ScoreTable:
        return forecast_table(trace, model, settings).table

    def alerts(trace: Trace, timeline: Timeline) -> tuple[Alert, ...]:
        return table(trace).alerts()

    return Detector(identifier, name, alerts, table)
