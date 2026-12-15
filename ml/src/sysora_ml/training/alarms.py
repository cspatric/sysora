import statistics
from collections import defaultdict
from collections.abc import Sequence
from dataclasses import dataclass

from .dataset import Example

HOUR_MS = 3_600_000


@dataclass(frozen=True)
class AlarmSummary:
    episodes: int
    false_episodes: int
    negative_hours: float
    events: int
    detected_events: int
    median_delay_seconds: float | None

    @property
    def false_episodes_per_hour(self) -> float | None:
        if self.negative_hours <= 0:
            return None
        return self.false_episodes / self.negative_hours

    @property
    def detection_rate(self) -> float | None:
        return self.detected_events / self.events if self.events else None


@dataclass
class _Episode:
    start: int
    end: int
    has_positive: bool


def _episodes(
    rows: Sequence[tuple[Example, float]], threshold: float, raise_after: int, clear_after: int
) -> list[_Episode]:
    raised: list[_Episode] = []
    active: _Episode | None = None
    quiet = 0
    streak = 0
    for example, score in rows:
        if score >= threshold:
            quiet = 0
            streak += 1
            if active is None and streak >= raise_after:
                active = _Episode(example.at, example.at, example.positive)
                raised.append(active)
        else:
            streak = 0
            if active is not None:
                quiet += 1
                if quiet >= clear_after:
                    active = None
                    quiet = 0
        if active is not None:
            active.end = example.at
            active.has_positive = active.has_positive or example.positive
    return raised


def _stretches(rows: Sequence[tuple[Example, float]], interval_ms: int) -> list[tuple[int, int]]:
    stretches: list[tuple[int, int]] = []
    begin: int | None = None
    previous = rows[0][0].at if rows else 0
    for example, _ in rows:
        broken = begin is not None and 2 * (example.at - previous) > 3 * interval_ms
        if begin is not None and (broken or not example.positive):
            stretches.append((begin, previous))
            begin = None
        if example.positive and begin is None:
            begin = example.at
        previous = example.at
    if begin is not None:
        stretches.append((begin, previous))
    return stretches


def summarize_alarms(
    examples: Sequence[Example],
    scores: Sequence[float],
    threshold: float,
    interval_ms: int,
    *,
    raise_after: int = 2,
    clear_after: int = 3,
) -> AlarmSummary:
    if len(examples) != len(scores):
        raise ValueError("every example needs a score")
    by_run: dict[str, list[tuple[Example, float]]] = defaultdict(list)
    for example, score in zip(examples, scores, strict=True):
        by_run[example.run].append((example, score))
    episodes = false_episodes = events = detected = negatives = 0
    delays: list[float] = []
    for rows in by_run.values():
        rows.sort(key=lambda row: row[0].at)
        negatives += sum(1 for example, _ in rows if not example.positive)
        raised = _episodes(rows, threshold, raise_after, clear_after)
        episodes += len(raised)
        false_episodes += sum(1 for episode in raised if not episode.has_positive)
        for begin, end in _stretches(rows, interval_ms):
            events += 1
            hits = [
                episode.start for episode in raised if episode.start <= end and episode.end >= begin
            ]
            if hits:
                detected += 1
                delays.append(max(0, min(hits) - begin) / 1_000)
    return AlarmSummary(
        episodes=episodes,
        false_episodes=false_episodes,
        negative_hours=negatives * interval_ms / HOUR_MS,
        events=events,
        detected_events=detected,
        median_delay_seconds=statistics.median(delays) if delays else None,
    )
