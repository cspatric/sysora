import statistics
from array import array
from collections import Counter, deque
from collections.abc import Sequence
from dataclasses import dataclass, field

import numpy as np
from numpy.lib.stride_tricks import sliding_window_view
from numpy.typing import NDArray

from .baselines import MAD_TO_SIGMA
from .readings import DEFAULT_EXCLUDED_METRICS, ReadingStream, minimum_scale
from .scores import Channel, Gating, Identity, ScoreTable, Source
from .trace import Series, Trace

FloatArray = NDArray[np.float64]
IntArray = NDArray[np.int64]

MILLISECONDS = 1_000
MINIMUM_PERIOD = 4
MINIMUM_CYCLES = 2
MINIMUM_EVALUATION = 10
MINIMUM_TREND_WINDOW = 3
HISTORY_SPAN_FACTOR = 4
REFRESH_SHARE = 20
OBSERVER = "baseline"
RULE = "baseline.seasonal_residual"


@dataclass(frozen=True)
class SeasonalConfig:
    periods_seconds: tuple[int, ...] = (300, 3_600, 86_400)
    max_history: int = 20_000
    min_history: int = 60
    trend_window: int = 30
    scale_window: int = 360
    threshold: float = 6.0
    persistence: int = 3
    recovery: int = 6
    refresh: int = 30
    relative_floor: float = 0.01
    min_gain: float = 0.9
    exclude_metrics: frozenset[str] = DEFAULT_EXCLUDED_METRICS
    exclude_prefixes: tuple[str, ...] = ()

    def __post_init__(self) -> None:
        if self.trend_window < MINIMUM_TREND_WINDOW:
            raise ValueError(f"the trend window needs at least {MINIMUM_TREND_WINDOW} readings")
        if self.min_history <= self.trend_window or self.max_history < self.min_history:
            raise ValueError("the history must hold more than the trend window")
        if self.scale_window < MINIMUM_EVALUATION or self.refresh < 1:
            raise ValueError("the scale window and the refresh must be positive")
        if not 0 < self.min_gain <= 1:
            raise ValueError("the gain a period must bring is a share between 0 and 1")
        if any(period < 1 for period in self.periods_seconds):
            raise ValueError("every period must be a positive number of seconds")
        Gating(self.threshold, self.persistence, self.recovery)


def phase_medians(grid: FloatArray) -> FloatArray:
    counts = (~np.isnan(grid)).sum(axis=0)
    ordered = np.sort(grid, axis=0)
    low = np.maximum((counts - 1) // 2, 0)
    high = counts // 2
    columns = np.arange(grid.shape[1])
    medians: FloatArray = (ordered[low, columns] + ordered[high, columns]) / 2.0
    medians[counts == 0] = np.nan
    return medians


def build_grid(
    ticks: IntArray, values: FloatArray, period: int, cycles: int
) -> tuple[FloatArray, int]:
    start = int(ticks[-1]) - cycles * period + 1
    keep = ticks >= start
    offsets = ticks[keep] - start
    grid = np.full((cycles, period), np.nan)
    grid[offsets // period, offsets % period] = values[keep]
    return grid, start


def seasonal_profile(grid: FloatArray, start: int, period: int) -> FloatArray:
    by_column = phase_medians(grid)
    known = by_column[~np.isnan(by_column)]
    centre = float(np.median(known)) if known.size else 0.0
    centred = np.nan_to_num(by_column - centre, nan=0.0)
    profile = np.zeros(period)
    profile[(np.arange(period) + start) % period] = centred
    return profile


def causal_residuals(series: FloatArray, width: int) -> FloatArray:
    windows = sliding_window_view(series, width)[:-1]
    residuals: FloatArray = series[width:] - np.median(windows, axis=1)
    return residuals


def robust_spread(residuals: FloatArray) -> float:
    centre = float(np.median(residuals))
    return MAD_TO_SIGMA * float(np.median(np.abs(residuals - centre)))


@dataclass(frozen=True)
class Fit:
    period: int
    profile: tuple[float, ...]
    scale: float

    def offset(self, tick: int) -> float:
        return self.profile[tick % self.period] if self.period else 0.0


@dataclass
class _Track:
    ticks: "array[int]" = field(default_factory=lambda: array("q"))
    values: "array[float]" = field(default_factory=lambda: array("d"))
    times: "array[int]" = field(default_factory=lambda: array("q"))
    scores: "array[float]" = field(default_factory=lambda: array("d"))
    trailing: deque[float] = field(default_factory=deque)
    fit: Fit | None = None
    since_refresh: int = 0


def _evaluate(
    ticks: IntArray, values: FloatArray, period: int, config: SeasonalConfig
) -> tuple[FloatArray, float, float] | None:
    span = int(ticks[-1] - ticks[0]) + 1
    cycles = span // period
    if cycles < MINIMUM_CYCLES or span > config.max_history * HISTORY_SPAN_FACTOR:
        return None
    grid, start = build_grid(ticks, values, period, cycles)
    earlier = seasonal_profile(grid[:-1], start, period)
    width = config.trend_window
    first = int(np.searchsorted(ticks, start + (cycles - 1) * period))
    begin = max(first - width, 0)
    skip = max(first - (begin + width), 0)
    deseasonalized = values[begin:] - earlier[ticks[begin:] % period]
    if len(deseasonalized) <= width:
        return None
    seasonal = causal_residuals(deseasonalized, width)[skip:]
    plain = causal_residuals(values[begin:], width)[skip:]
    if len(seasonal) < MINIMUM_EVALUATION:
        return None
    return seasonal_profile(grid, start, period), robust_spread(seasonal), robust_spread(plain)


def _fit(
    ticks: IntArray, values: FloatArray, series: Series, config: SeasonalConfig, periods: list[int]
) -> Fit:
    width = config.trend_window
    tail = values[-(config.scale_window + width) :]
    floor = max(
        config.relative_floor * abs(float(np.median(values[-width:]))), minimum_scale(series)
    )
    best: tuple[float, int, FloatArray] | None = None
    for period in periods:
        evaluated = _evaluate(ticks, values, period, config)
        if evaluated is None:
            continue
        profile, seasonal, plain = evaluated
        if (
            plain > 0
            and seasonal <= config.min_gain * plain
            and (best is None or seasonal < best[0])
        ):
            best = (seasonal, period, profile)
    if best is not None:
        return Fit(best[1], tuple(float(item) for item in best[2]), max(best[0], floor))
    return Fit(0, (), max(robust_spread(causal_residuals(tail, width)), floor))


def periods_in_readings(config: SeasonalConfig, interval_ms: int) -> list[int]:
    if interval_ms <= 0:
        return []
    found = {seconds * MILLISECONDS // interval_ms for seconds in config.periods_seconds}
    return sorted(
        period for period in found if period >= MINIMUM_PERIOD and 2 * period <= config.max_history
    )


def seasonal_table(trace: Trace, config: SeasonalConfig | None = None) -> ScoreTable:
    config = config or SeasonalConfig()
    periods = periods_in_readings(config, trace.header.interval_ms)
    tracks: dict[Series, _Track] = {}
    judged: set[Series] = set()
    count = 0
    stream = ReadingStream(trace, config.exclude_metrics, config.exclude_prefixes)
    for reading in stream:
        count += 1
        track = tracks.setdefault(reading.series, _Track())
        length = len(track.values)
        offset = 0.0
        if length >= config.min_history:
            judged.add(reading.series)
            if track.fit is None or track.since_refresh >= max(
                config.refresh, length // REFRESH_SHARE
            ):
                _refit(track, reading.series, config, periods)
            track.since_refresh += 1
            fit = track.fit
            if fit is not None:
                offset = fit.offset(reading.tick)
                prediction = statistics.median(track.trailing) + offset
                track.times.append(reading.at)
                track.scores.append(abs(reading.value - prediction) / fit.scale)
        track.ticks.append(reading.tick)
        track.values.append(reading.value)
        track.trailing.append(reading.value - offset)
        if length + 1 > 2 * config.max_history:
            del track.ticks[: -config.max_history]
            del track.values[: -config.max_history]
    channels = tuple(
        Channel(Source.of(series), track.times, track.scores)
        for series, track in tracks.items()
        if len(track.scores)
    )
    return ScoreTable(
        identity=Identity(OBSERVER, RULE),
        gating=Gating(config.threshold, config.persistence, config.recovery),
        channels=channels,
        series=len(stream.seen),
        judged=len(judged),
        readings=count,
        excluded=len(stream.excluded),
        notes=_notes(tracks, judged, config, trace.header.interval_ms),
        facts=_facts(tracks, judged),
    )


def _refit(track: _Track, series: Series, config: SeasonalConfig, periods: list[int]) -> None:
    ticks = np.array(track.ticks, dtype=np.int64)
    values = np.array(track.values, dtype=np.float64)
    fit = _fit(ticks, values, series, config, periods)
    width = config.trend_window
    recent = values[-width:]
    if fit.period:
        recent = recent - np.array(fit.profile)[ticks[-width:] % fit.period]
    track.fit = fit
    track.trailing = deque((float(item) for item in recent), maxlen=width)
    track.since_refresh = 0


def _facts(tracks: dict[Series, _Track], judged: set[Series]) -> dict[str, int]:
    seasonal = sum(
        1
        for series, track in tracks.items()
        if series in judged and track.fit is not None and track.fit.period
    )
    return {"judged_series": len(judged), "seasonal_series": seasonal}


def _notes(
    tracks: dict[Series, _Track], judged: set[Series], config: SeasonalConfig, interval_ms: int
) -> tuple[str, ...]:
    used: Counter[int] = Counter(
        track.fit.period
        for series, track in tracks.items()
        if series in judged and track.fit is not None
    )
    total = sum(used.values())
    seasonal = total - used[0]
    usable = periods_in_readings(config, interval_ms)
    seconds = ", ".join(f"{period * interval_ms // MILLISECONDS} s" for period in usable)
    lines = [
        f"B2 judged {total} series: {seasonal} with a seasonal component and "
        f"{used[0]} with a robust trend only (rolling median of {config.trend_window} readings)"
    ]
    if seasonal == 0:
        lines.append(
            "no series had two full periods of history in the candidate periods"
            + (f" ({seconds})" if seconds else "")
            + " or the period did not reduce the residual, so B2 reduced to a robust trend"
        )
    for period in sorted(item for item in used if item):
        lines.append(
            f"period of {period * interval_ms // MILLISECONDS} s used on {used[period]} series"
        )
    return tuple(lines)


def seasonal_decomposition(
    values: Sequence[float], period: int, trend_window: int
) -> tuple[FloatArray, FloatArray]:
    data = np.asarray(values, dtype=np.float64)
    ticks = np.arange(len(data), dtype=np.int64)
    cycles = len(data) // period
    if cycles < MINIMUM_CYCLES:
        raise ValueError("a seasonal profile needs two full periods")
    grid, start = build_grid(ticks, data, period, cycles)
    profile = seasonal_profile(grid, start, period)
    deseasonalized = data - profile[ticks % period]
    return profile, causal_residuals(deseasonalized, trend_window)
