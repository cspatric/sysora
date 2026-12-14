import statistics
from collections import deque
from collections.abc import Mapping
from dataclasses import dataclass

from .alerts import Alert
from .trace import Series, Trace

MAD_TO_SIGMA = 1.4826
MINIMUM_HISTORY = 2
MILLISECONDS = 1_000
OBSERVER = "baseline"
RULE = "baseline.robust_z"
SEVERITY = "warning"

DOMAIN_BY_PREFIX: Mapping[str, str] = {
    "mem": "memory",
    "swap": "memory",
    "vm": "memory",
    "cpu": "cpu",
    "load": "cpu",
    "disk": "storage",
    "fs": "storage",
    "net": "network",
    "tcp": "network",
    "kernel": "kernel",
    "cgroup": "container",
    "agent": "agent",
}

DOMAIN_BY_PRESSURE: Mapping[str, str] = {"cpu": "cpu", "memory": "memory", "io": "storage"}

MINIMUM_SCALE: Mapping[str, float] = {
    "percent": 1.0,
    "ratio": 0.01,
    "count": 1.0,
    "seconds": 0.001,
    "microseconds": 1_000.0,
    "cores": 0.1,
    "count_per_second": 1.0,
    "bytes": 1_048_576.0,
    "bytes_per_second": 65_536.0,
}


@dataclass(frozen=True)
class RobustZ:
    window: int = 360
    min_history: int = 60
    threshold: float = 6.0
    persistence: int = 3
    recovery: int = 6
    refresh: int = 10
    relative_floor: float = 0.01
    exclude_metrics: frozenset[str] = frozenset({"host.uptime_seconds"})
    exclude_prefixes: tuple[str, ...] = ()

    def __post_init__(self) -> None:
        if self.window < self.min_history or self.min_history < MINIMUM_HISTORY:
            raise ValueError(
                f"the window must hold at least min_history, and that at least {MINIMUM_HISTORY}"
            )
        if self.threshold <= 0 or self.persistence < 1 or self.recovery < 1 or self.refresh < 1:
            raise ValueError("threshold, persistence, recovery and refresh must be positive")

    def excludes(self, series: Series) -> bool:
        return series.metric in self.exclude_metrics or series.metric.startswith(
            self.exclude_prefixes
        )


@dataclass
class _State:
    history: deque[float]
    stats: tuple[float, float] | None = None
    since_refresh: int = 0
    exceeding: int = 0
    normal: int = 0
    active: bool = False
    previous: tuple[int, float] | None = None


@dataclass(frozen=True)
class BaselineRun:
    alerts: tuple[Alert, ...]
    series: int
    evaluated: int
    insufficient: int
    excluded: int = 0


def domain_of(series: Series) -> str:
    prefix = series.metric.split(".", 1)[0]
    if prefix == "pressure":
        return DOMAIN_BY_PRESSURE.get(dict(series.labels).get("resource", ""), "other")
    return DOMAIN_BY_PREFIX.get(prefix, "other")


def _scale(history: deque[float], median: float, series: Series, config: RobustZ) -> float:
    deviations = [abs(value - median) for value in history]
    spread = MAD_TO_SIGMA * statistics.median(deviations)
    unit = f"{series.unit}_per_second" if series.is_counter else series.unit
    return max(spread, config.relative_floor * abs(median), MINIMUM_SCALE.get(unit, 0.0))


def _measure(state: _State, series: Series, at: int, value: float, reset: bool) -> float | None:
    if not series.is_counter:
        return value
    previous = state.previous
    state.previous = (at, value)
    if reset or previous is None:
        return None
    seconds = (at - previous[0]) / MILLISECONDS
    if seconds <= 0 or value < previous[1]:
        return None
    return (value - previous[1]) / seconds


def detect(trace: Trace, config: RobustZ | None = None) -> BaselineRun:
    config = config or RobustZ()
    states: dict[Series, _State] = {}
    alerts: list[Alert] = []
    excluded: set[Series] = set()
    judged: set[Series] = set()
    for tick in trace.ticks:
        resets = {(item.metric, item.labels) for item in tick.interruptions}
        for series, raw in tick.values.items():
            if series in excluded:
                continue
            if config.excludes(series):
                excluded.add(series)
                continue
            state = states.setdefault(series, _State(deque(maxlen=config.window)))
            value = _measure(state, series, tick.at, raw, (series.metric, series.labels) in resets)
            if value is None:
                continue
            if len(state.history) >= config.min_history:
                judged.add(series)
                if _judge(state, series, value, config):
                    alerts.append(_alert(series, tick.at))
            state.history.append(value)
    return BaselineRun(
        alerts=tuple(sorted(alerts, key=lambda alert: alert.at)),
        series=len(states),
        evaluated=len(judged),
        insufficient=len(states) - len(judged),
        excluded=len(excluded),
    )


def _judge(state: _State, series: Series, value: float, config: RobustZ) -> bool:
    if state.stats is None or state.since_refresh >= config.refresh:
        median = statistics.median(state.history)
        state.stats = (median, _scale(state.history, median, series, config))
        state.since_refresh = 0
    state.since_refresh += 1
    median, scale = state.stats
    exceeded = abs(value - median) / scale > config.threshold
    raised = False
    if exceeded:
        state.exceeding += 1
        state.normal = 0
        if not state.active and state.exceeding >= config.persistence:
            state.active = True
            raised = True
    else:
        state.exceeding = 0
        state.normal += 1
        if state.active and state.normal >= config.recovery:
            state.active = False
    return raised


def _alert(series: Series, at: int) -> Alert:
    return Alert(
        at=at,
        observer=OBSERVER,
        rule=RULE,
        domain=domain_of(series),
        severity=SEVERITY,
        metric=series.metric,
        labels=series.labels,
    )
