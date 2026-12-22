import random
from collections.abc import Callable
from dataclasses import dataclass, replace
from functools import partial

from .metrics import EvaluationError
from .trace import Interruption, Tick, Trace

Transform = Callable[[Trace], Trace]


@dataclass(frozen=True)
class Perturbation:
    name: str
    kind: str
    apply: Transform


def drop_prefixes(trace: Trace, prefixes: tuple[str, ...]) -> Trace:
    if not prefixes or any(not prefix for prefix in prefixes):
        raise EvaluationError("dropping a collector needs at least one non-empty metric prefix")
    ticks = tuple(
        Tick(
            tick.at,
            {
                series: value
                for series, value in tick.values.items()
                if not series.metric.startswith(prefixes)
            },
            tuple(item for item in tick.interruptions if not item.metric.startswith(prefixes)),
        )
        for tick in trace.ticks
    )
    return replace(trace, ticks=ticks)


def dropout(trace: Trace, fraction: float, seed: int) -> Trace:
    if not 0 <= fraction < 1:
        raise EvaluationError("the share of dropped values must be at least 0 and below 1")
    generator = random.Random(seed)
    ticks = tuple(
        Tick(
            tick.at,
            {
                series: value
                for series, value in tick.values.items()
                if generator.random() >= fraction
            },
            tick.interruptions,
        )
        for tick in trace.ticks
    )
    return replace(trace, ticks=ticks)


def stride(trace: Trace, every: int) -> Trace:
    if every < 1:
        raise EvaluationError("keeping every k-th tick needs k of at least 1")
    kept: list[Tick] = []
    carried: list[Interruption] = []
    for index, tick in enumerate(trace.ticks):
        carried.extend(tick.interruptions)
        if index % every == 0:
            kept.append(Tick(tick.at, tick.values, tuple(carried)))
            carried = []
    header = replace(trace.header, interval_ms=trace.header.interval_ms * every)
    return Trace(header, tuple(kept), trace.truncated)


COLLECTORS: tuple[tuple[str, tuple[str, ...]], ...] = (
    ("pressure", ("pressure.",)),
    ("cgroup", ("cgroup.",)),
    ("disk", ("disk.",)),
)
DROPOUT_FRACTIONS = (0.1, 0.3)
STRIDES = (2, 5)


def default_perturbations(seed: int = 0) -> tuple[Perturbation, ...]:
    found: list[Perturbation] = []
    for name, prefixes in COLLECTORS:
        found.append(
            Perturbation(
                f"collector unsupported: {name}",
                "collector",
                partial(drop_prefixes, prefixes=prefixes),
            )
        )
    for fraction in DROPOUT_FRACTIONS:
        found.append(
            Perturbation(
                f"missing data: {round(fraction * 100)}% of the values",
                "missing",
                partial(dropout, fraction=fraction, seed=seed),
            )
        )
    for every in STRIDES:
        found.append(
            Perturbation(
                f"budget cut: every {every}th tick", "budget", partial(stride, every=every)
            )
        )
    return tuple(found)
