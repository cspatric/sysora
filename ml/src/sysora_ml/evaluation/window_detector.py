import importlib.util
import warnings
from array import array
from dataclasses import dataclass
from typing import Any, Protocol

import numpy as np
from numpy.lib.stride_tricks import sliding_window_view
from numpy.typing import NDArray

from .baselines import MAD_TO_SIGMA
from .readings import DEFAULT_EXCLUDED_METRICS, ReadingStream, minimum_scale
from .scores import Channel, Gating, Identity, ScoreTable, Source
from .trace import Series, Trace

FloatArray = NDArray[np.float64]

OBSERVER = "baseline"
RULE = "baseline.window_forest"
FEATURES = ("mean", "std", "min", "max", "change")
BLOCK = 256
MINIMUM_HALF = 2
RELATIVE_FLOOR = 0.01
SKLEARN = "sklearn"
UNATTRIBUTED = Source("baseline.window", (), "other")


class AnomalyModel(Protocol):
    def fit(self, features: FloatArray) -> None: ...

    def score(self, features: FloatArray) -> FloatArray: ...


def scikit_learn_available() -> bool:
    return importlib.util.find_spec(SKLEARN) is not None


class IsolationForestModel:
    def __init__(self, seed: int = 0, estimators: int = 100) -> None:
        self._seed = seed
        self._estimators = estimators
        self._forest: Any = None

    def fit(self, features: FloatArray) -> None:
        from sklearn.ensemble import IsolationForest

        self._forest = IsolationForest(n_estimators=self._estimators, random_state=self._seed).fit(
            features
        )

    def score(self, features: FloatArray) -> FloatArray:
        if self._forest is None:
            raise RuntimeError("the model was not fitted")
        return np.asarray(-self._forest.score_samples(features), dtype=np.float64)


@dataclass(frozen=True)
class WindowConfig:
    window: int = 10
    stride: int = 2
    fit_fraction: float = 0.4
    min_windows: int = 8
    min_coverage: float = 0.8
    threshold: float = 0.65
    persistence: int = 2
    recovery: int = 4
    attribution: int = 3
    min_deviation: float = 3.0
    seed: int = 0
    exclude_metrics: frozenset[str] = DEFAULT_EXCLUDED_METRICS
    exclude_prefixes: tuple[str, ...] = ()

    def __post_init__(self) -> None:
        if self.window < MINIMUM_HALF * 2 or self.stride < 1 or self.min_windows < 1:
            raise ValueError("a window needs at least four ticks, a stride and a minimum count")
        if not 0 < self.fit_fraction < 1 or not 0 < self.min_coverage <= 1:
            raise ValueError("the fit fraction and the coverage are shares between 0 and 1")
        if self.attribution < 1:
            raise ValueError("an alert names at least one domain")
        Gating(self.threshold, self.persistence, self.recovery)


def window_features(matrix: FloatArray, starts: NDArray[np.int64], window: int) -> FloatArray:
    series = matrix.shape[1]
    half = window // 2
    features = np.full((len(starts), series, len(FEATURES)), np.nan)
    with warnings.catch_warnings():
        warnings.simplefilter("ignore", RuntimeWarning)
        views = sliding_window_view(matrix, window, axis=0)
        for begin in range(0, len(starts), BLOCK):
            chosen = starts[begin : begin + BLOCK]
            block = views[chosen]
            rows = slice(begin, begin + len(chosen))
            features[rows, :, 0] = np.nanmean(block, axis=2)
            features[rows, :, 1] = np.nanstd(block, axis=2)
            features[rows, :, 2] = np.nanmin(block, axis=2)
            features[rows, :, 3] = np.nanmax(block, axis=2)
            features[rows, :, 4] = np.nanmean(block[:, :, half:], axis=2) - np.nanmean(
                block[:, :, :half], axis=2
            )
    return features


def _insufficient(stream: ReadingStream, config: WindowConfig, reason: str) -> ScoreTable:
    return ScoreTable(
        identity=Identity(OBSERVER, RULE),
        gating=Gating(config.threshold, config.persistence, config.recovery),
        channels=(),
        series=len(stream.seen),
        judged=0,
        readings=0,
        excluded=len(stream.excluded),
        notes=(f"B3 judged nothing: {reason}",),
    )


def _matrix(stream: ReadingStream, ticks: int) -> tuple[FloatArray, list[Series]]:
    columns: dict[Series, int] = {}
    rows: array[int] = array("q")
    cols: array[int] = array("q")
    values: array[float] = array("d")
    for reading in stream:
        rows.append(reading.tick)
        cols.append(columns.setdefault(reading.series, len(columns)))
        values.append(reading.value)
    matrix = np.full((ticks, len(columns)), np.nan)
    matrix[np.frombuffer(rows, dtype=np.int64), np.frombuffer(cols, dtype=np.int64)] = (
        np.frombuffer(values, dtype=np.float64)
    )
    return matrix, list(columns)


def _deviations(fit: FloatArray, scored: FloatArray, series: list[Series]) -> FloatArray:
    centre = np.median(fit, axis=0)
    spread = MAD_TO_SIGMA * np.median(np.abs(fit - centre), axis=0)
    floors = np.repeat([minimum_scale(item) for item in series], len(FEATURES))
    scale = np.maximum(np.maximum(spread, floors), RELATIVE_FLOOR * np.abs(centre))
    scale = np.where(scale > 0, scale, 1.0)
    z = np.abs(scored - centre) / scale
    deviation: FloatArray = z.reshape(len(scored), len(series), len(FEATURES)).max(axis=2)
    return deviation


def _attribute(row: FloatArray, series: list[Series], config: WindowConfig) -> tuple[Source, ...]:
    chosen: list[Source] = []
    domains: set[str] = set()
    for index in np.argsort(-row, kind="stable"):
        if chosen and row[index] < config.min_deviation:
            break
        source = Source.of(series[int(index)])
        if source.domain in domains:
            continue
        domains.add(source.domain)
        chosen.append(source)
        if len(chosen) == config.attribution:
            break
    return tuple(chosen)


def window_table(
    trace: Trace, config: WindowConfig | None = None, model: AnomalyModel | None = None
) -> ScoreTable:
    config = config or WindowConfig()
    stream = ReadingStream(trace, config.exclude_metrics, config.exclude_prefixes)
    ticks = len(trace.ticks)
    matrix, ordered = _matrix(stream, ticks)
    fit_end = int(ticks * config.fit_fraction)
    starts = np.arange(0, max(ticks - config.window + 1, 0), config.stride, dtype=np.int64)
    fit_starts = starts[starts + config.window <= fit_end]
    scored_starts = starts[starts + config.window > fit_end]
    if len(fit_starts) < config.min_windows or len(scored_starts) == 0:
        return _insufficient(
            stream,
            config,
            f"{len(fit_starts)} windows fit in the first {fit_end} ticks and at least "
            f"{config.min_windows} are needed, or no window follows them",
        )
    coverage = (~np.isnan(matrix[:fit_end])).mean(axis=0)
    selected = np.flatnonzero(coverage >= config.min_coverage)
    if not len(selected):
        return _insufficient(stream, config, "no series was present in enough of the fit ticks")
    matrix = matrix[:, selected]
    series = [ordered[int(index)] for index in selected]
    features = window_features(matrix, np.concatenate([fit_starts, scored_starts]), config.window)
    flat = features.reshape(len(features), -1)
    fit_part = flat[: len(fit_starts)]
    scored_part = flat[len(fit_starts) :]
    with warnings.catch_warnings():
        warnings.simplefilter("ignore", RuntimeWarning)
        medians = np.nan_to_num(np.nanmedian(fit_part, axis=0), nan=0.0)
    fit_part = np.where(np.isnan(fit_part), medians, fit_part)
    scored_part = np.where(np.isnan(scored_part), medians, scored_part)
    detector = model or IsolationForestModel(config.seed)
    detector.fit(fit_part)
    scores = detector.score(scored_part)
    deviations = _deviations(fit_part, scored_part, series)
    times = array("q", (trace.ticks[int(start) + config.window - 1].at for start in scored_starts))
    attributions = tuple(_attribute(row, series, config) for row in deviations)
    channel = Channel(
        UNATTRIBUTED,
        times,
        array("d", (float(score) for score in scores)),
        attributions,
    )
    return ScoreTable(
        identity=Identity(OBSERVER, RULE),
        gating=Gating(config.threshold, config.persistence, config.recovery),
        channels=(channel,),
        series=len(stream.seen),
        judged=len(series),
        readings=int(np.count_nonzero(~np.isnan(matrix))),
        excluded=len(stream.excluded),
        notes=(
            f"B3 fitted on the first {fit_end} ticks of the run ({len(fit_starts)} windows of "
            f"{config.window} ticks) over {len(series)} series, and scored "
            f"{len(scored_starts)} windows; the first {fit_end} ticks are assumed normal",
        ),
        facts={
            "fit_ticks": fit_end,
            "fit_windows": len(fit_starts),
            "scored_windows": len(scored_starts),
            "series": len(series),
        },
    )
