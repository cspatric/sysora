import statistics
from array import array
from collections import deque
from collections.abc import Iterator, Mapping, Sequence
from dataclasses import dataclass, field
from functools import cached_property
from itertools import groupby

from .alerts import Alert
from .baselines import MAD_TO_SIGMA, RobustZ, domain_of
from .readings import ReadingStream, minimum_scale
from .trace import Labels, Series, Trace

SEVERITY = "warning"


@dataclass(frozen=True)
class Source:
    metric: str
    labels: Labels
    domain: str

    @classmethod
    def of(cls, series: Series) -> "Source":
        return cls(series.metric, series.labels, domain_of(series))


@dataclass(frozen=True)
class Identity:
    observer: str
    rule: str
    severity: str = SEVERITY


@dataclass(frozen=True)
class Gating:
    threshold: float
    persistence: int
    recovery: int

    def __post_init__(self) -> None:
        if self.threshold <= 0 or self.persistence < 1 or self.recovery < 1:
            raise ValueError("threshold, persistence and recovery must be positive")


@dataclass(frozen=True)
class Channel:
    source: Source
    times: "array[int]"
    scores: "array[float]"
    attributions: tuple[tuple[Source, ...], ...] = ()

    def sources_at(self, index: int) -> tuple[Source, ...]:
        return self.attributions[index] if self.attributions else (self.source,)

    def level(self, persistence: int) -> float:
        count = len(self.scores)
        if count < persistence:
            return 0.0
        if persistence == 1:
            return max(self.scores)
        return max(
            min(self.scores[index : index + persistence])
            for index in range(count - persistence + 1)
        )


@dataclass(frozen=True)
class ScoreTable:
    identity: Identity
    gating: Gating
    channels: tuple[Channel, ...]
    series: int
    judged: int
    readings: int
    excluded: int = 0
    notes: tuple[str, ...] = ()
    facts: Mapping[str, int] = field(default_factory=dict)

    @property
    def insufficient(self) -> int:
        return self.series - self.judged

    @cached_property
    def levels(self) -> tuple[float, ...]:
        return tuple(channel.level(self.gating.persistence) for channel in self.channels)

    def alerts(self) -> tuple[Alert, ...]:
        return alerts_at(self, self.gating.threshold)

    def alerts_at(self, threshold: float) -> tuple[Alert, ...]:
        return alerts_at(self, threshold)


def raise_indices(
    scores: Sequence[float], threshold: float, persistence: int, recovery: int
) -> Iterator[int]:
    position = 0
    active = False
    for exceeded, group in groupby(scores, key=lambda score: score > threshold):
        length = sum(1 for _ in group)
        if exceeded:
            if not active and length >= persistence:
                active = True
                yield position + persistence - 1
        elif active and length >= recovery:
            active = False
        position += length


def alerts_at(table: ScoreTable, threshold: float) -> tuple[Alert, ...]:
    gating = table.gating
    alerts: list[Alert] = []
    for channel, level in zip(table.channels, table.levels, strict=True):
        if level <= threshold:
            continue
        for index in raise_indices(channel.scores, threshold, gating.persistence, gating.recovery):
            alerts.extend(
                Alert(
                    at=channel.times[index],
                    observer=table.identity.observer,
                    rule=table.identity.rule,
                    domain=source.domain,
                    severity=table.identity.severity,
                    metric=source.metric,
                    labels=source.labels,
                )
                for source in channel.sources_at(index)
            )
    return tuple(sorted(alerts, key=lambda alert: alert.at))


@dataclass
class _Track:
    history: deque[float]
    times: "array[int]"
    scores: "array[float]"
    stats: tuple[float, float] | None = None
    since_refresh: int = 0


def _spread(history: deque[float], median: float, series: Series, config: RobustZ) -> float:
    deviations = [abs(value - median) for value in history]
    spread = MAD_TO_SIGMA * statistics.median(deviations)
    return max(spread, config.relative_floor * abs(median), minimum_scale(series))


def robust_z_table(trace: Trace, config: RobustZ | None = None) -> ScoreTable:
    config = config or RobustZ()
    tracks: dict[Series, _Track] = {}
    judged: set[Series] = set()
    count = 0
    stream = ReadingStream(trace, config.exclude_metrics, config.exclude_prefixes)
    for reading in stream:
        count += 1
        track = tracks.get(reading.series)
        if track is None:
            track = _Track(deque(maxlen=config.window), array("q"), array("d"))
            tracks[reading.series] = track
        if len(track.history) >= config.min_history:
            judged.add(reading.series)
            if track.stats is None or track.since_refresh >= config.refresh:
                median = statistics.median(track.history)
                track.stats = (median, _spread(track.history, median, reading.series, config))
                track.since_refresh = 0
            track.since_refresh += 1
            median, scale = track.stats
            track.times.append(reading.at)
            track.scores.append(abs(reading.value - median) / scale)
        track.history.append(reading.value)
    channels = tuple(
        Channel(Source.of(series), track.times, track.scores)
        for series, track in tracks.items()
        if len(track.scores)
    )
    return ScoreTable(
        identity=Identity("baseline", "baseline.robust_z"),
        gating=Gating(config.threshold, config.persistence, config.recovery),
        channels=channels,
        series=len(stream.seen),
        judged=len(judged),
        readings=count,
        excluded=len(stream.excluded),
    )
