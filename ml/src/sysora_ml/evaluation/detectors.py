import importlib.util
from collections.abc import Callable
from dataclasses import dataclass

from .alerts import Alert
from .baselines import RobustZ, detect
from .metrics import EvaluationError
from .oracle import oracle_alerts
from .scores import ScoreTable, robust_z_table
from .timeline import Timeline
from .trace import Trace

IMPLEMENTED = "implemented"
INTERFACE_ONLY = "interface-only"
NOT_IMPLEMENTED = "not-implemented"
INSTALL = "uv sync --extra bench"
NOT_RUN_NO_MODEL = "not run: model not available on this host"

BASELINES = {
    "b1": "robust z-score",
    "b2": "seasonal decomposition with a robust residual",
    "b3": "isolation forest on window features",
    "b7": "oracle",
}

NEEDS: dict[str, tuple[str, ...]] = {"b2": ("numpy",), "b3": ("numpy", "sklearn")}


@dataclass(frozen=True)
class BaselineInfo:
    id: str
    name: str
    status: str
    detail: str


CATALOG: tuple[BaselineInfo, ...] = (
    BaselineInfo(
        "b0",
        "default rules of the agent",
        IMPLEMENTED,
        "the alerts.jsonl of the run, made by sysora replay with the models off",
    ),
    BaselineInfo("b1", BASELINES["b1"], IMPLEMENTED, "median and MAD over a sliding window"),
    BaselineInfo(
        "b2",
        BASELINES["b2"],
        IMPLEMENTED,
        "seasonal profile of phase medians when two full periods exist, else a rolling median",
    ),
    BaselineInfo(
        "b3",
        BASELINES["b3"],
        IMPLEMENTED,
        "isolation forest over window features; needs the optional group bench",
    ),
    BaselineInfo(
        "b4",
        "pretrained time-series foundation model, zero-shot",
        INTERFACE_ONLY,
        f"the ForecastModel protocol and the forecast residual detector exist; {NOT_RUN_NO_MODEL}",
    ),
    BaselineInfo(
        "b5",
        "run every tool in a fixed order",
        NOT_IMPLEMENTED,
        "it needs the diagnosis tools of a later milestone, and nothing was run",
    ),
    BaselineInfo(
        "b6",
        "language model given a raw metric dump",
        INTERFACE_ONLY,
        f"the RawDumpReasoner protocol and its scoring exist; {NOT_RUN_NO_MODEL}",
    ),
    BaselineInfo(
        "b7",
        BASELINES["b7"],
        IMPLEMENTED,
        "knows the timeline: one alert at each fault onset, in the domains of the fault",
    ),
)


@dataclass(frozen=True)
class Detector:
    id: str
    name: str
    alerts: Callable[[Trace, Timeline], tuple[Alert, ...]]
    table: Callable[[Trace], ScoreTable] | None = None


def unavailable(identifier: str) -> str | None:
    for module in NEEDS.get(identifier, ()):
        if importlib.util.find_spec(module) is None:
            return f"{module} is not installed; install the optional group with {INSTALL}"
    return None


def _b1_alerts(trace: Trace, timeline: Timeline) -> tuple[Alert, ...]:
    return detect(trace, RobustZ()).alerts


def _b2_table(trace: Trace) -> ScoreTable:
    from .seasonal import seasonal_table

    return seasonal_table(trace)


def _b2_alerts(trace: Trace, timeline: Timeline) -> tuple[Alert, ...]:
    return _b2_table(trace).alerts()


def _b3_table(trace: Trace) -> ScoreTable:
    from .window_detector import window_table

    return window_table(trace)


def _b3_alerts(trace: Trace, timeline: Timeline) -> tuple[Alert, ...]:
    return _b3_table(trace).alerts()


def _b7_alerts(trace: Trace, timeline: Timeline) -> tuple[Alert, ...]:
    return oracle_alerts(trace, timeline)


REGISTRY: dict[str, Detector] = {
    "b1": Detector("b1", BASELINES["b1"], _b1_alerts, robust_z_table),
    "b2": Detector("b2", BASELINES["b2"], _b2_alerts, _b2_table),
    "b3": Detector("b3", BASELINES["b3"], _b3_alerts, _b3_table),
    "b7": Detector("b7", BASELINES["b7"], _b7_alerts),
}


def detector(identifier: str) -> Detector:
    found = REGISTRY.get(identifier)
    if found is None:
        raise EvaluationError(f"unknown baseline {identifier!r}")
    reason = unavailable(identifier)
    if reason is not None:
        raise EvaluationError(f"baseline {identifier} cannot run: {reason}")
    return found


def run_baseline(identifier: str, trace: Trace, timeline: Timeline) -> tuple[Alert, ...]:
    return detector(identifier).alerts(trace, timeline)


def implemented_ids() -> frozenset[str]:
    return frozenset(info.id for info in CATALOG if info.status == IMPLEMENTED)
