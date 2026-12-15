import bisect
from collections.abc import Sequence
from dataclasses import dataclass
from typing import Protocol

from ..evaluation.trace import Series, Tick
from .runs import Run
from .windows import FeatureKey


class LabelError(ValueError):
    pass


class LabelRule(Protocol):
    def label(self, run: Run, times: Sequence[int]) -> list[bool | None]: ...

    def describe(self) -> str: ...


def _values_of(ticks: Sequence[Tick], target: FeatureKey) -> list[float | None]:
    matches: dict[Series, bool] = {}
    values: list[float | None] = []
    for tick in ticks:
        found: float | None = None
        for series, value in tick.values.items():
            if series not in matches:
                matches[series] = FeatureKey(series.metric, series.labels) == target
            if matches[series]:
                found = value
                break
        values.append(found)
    return values


@dataclass(frozen=True)
class FutureLevel:
    target: FeatureKey
    level: float
    horizon_ms: int
    above: bool = True
    exclude_in_breach: bool = True

    def __post_init__(self) -> None:
        if self.horizon_ms < 1:
            raise LabelError("the horizon must be at least one millisecond")

    def _breached(self, value: float) -> bool:
        return value >= self.level if self.above else value <= self.level

    def describe(self) -> str:
        direction = "reaches or exceeds" if self.above else "falls to or below"
        scope = "from a state that is not already in breach" if self.exclude_in_breach else ""
        text = (
            f"{self.target.render()} {direction} {self.level:g} within "
            f"{self.horizon_ms / 1000:g} s {scope}"
        )
        return text.strip()

    def label(self, run: Run, times: Sequence[int]) -> list[bool | None]:
        ticks = run.trace.ticks
        moments = [tick.at for tick in ticks]
        values = _values_of(ticks, self.target)
        breaches = [0]
        presences = [0]
        for value in values:
            breaches.append(breaches[-1] + (value is not None and self._breached(value)))
            presences.append(presences[-1] + (value is not None))
        last = moments[-1] if moments else 0
        labels: list[bool | None] = []
        for at in times:
            index = bisect.bisect_left(moments, at)
            if index >= len(moments) or moments[index] != at:
                raise LabelError(f"run {run.name!r} has no round at {at}")
            current = values[index]
            if self.exclude_in_breach and (current is None or self._breached(current)):
                labels.append(None)
                continue
            if last < at + self.horizon_ms:
                labels.append(None)
                continue
            start = bisect.bisect_right(moments, at)
            end = bisect.bisect_right(moments, at + self.horizon_ms)
            if breaches[end] - breaches[start] > 0:
                labels.append(True)
            elif presences[end] - presences[start] == end - start and end > start:
                labels.append(False)
            else:
                labels.append(None)
        return labels


@dataclass(frozen=True)
class DuringFaults:
    domains: frozenset[str]

    def describe(self) -> str:
        names = ", ".join(sorted(self.domains)) or "any domain"
        return f"a fault of {names} is active, from its onset to its end"

    def label(self, run: Run, times: Sequence[int]) -> list[bool | None]:
        if run.timeline is None:
            raise LabelError(f"run {run.name!r} has no fault timeline, and the labels need one")
        faults = [
            fault
            for fault in run.timeline.faults
            if not fault.domains or fault.domains & self.domains
        ]
        labels: list[bool | None] = []
        for at in times:
            state: bool | None = False
            for fault in faults:
                if fault.onset <= at <= fault.end:
                    state = True
                    break
                if fault.covers(at):
                    state = None
            labels.append(state)
        return labels
