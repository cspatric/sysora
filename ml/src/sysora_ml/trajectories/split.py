import datetime
import random
from collections.abc import Mapping, Sequence
from dataclasses import dataclass

from .record import Trajectory

TRAIN = "train"
VALIDATION = "validation"
HELD_OUT = "held_out"
SPLIT_ORDER = (TRAIN, VALIDATION, HELD_OUT)


class SplitError(ValueError):
    pass


@dataclass(frozen=True)
class Leak:
    kind: str
    id: str
    splits: tuple[str, ...]


@dataclass(frozen=True)
class SplitResult:
    splits: Mapping[str, tuple[Trajectory, ...]]
    groups: Mapping[str, tuple[str, ...]]
    forced_by_cutoff: int


def group_keys(record: Trajectory) -> tuple[str, ...]:
    keys: list[str] = []
    if record.provenance.repository is not None:
        keys.append(f"repository:{record.provenance.repository.id}")
    if record.provenance.incident is not None:
        keys.append(f"incident:{record.provenance.incident.id}")
    if not keys:
        raise SplitError(f"trajectory {record.id!r} has neither a repository nor an incident")
    return tuple(keys)


class _Components:
    def __init__(self) -> None:
        self._parent: dict[str, str] = {}

    def find(self, key: str) -> str:
        self._parent.setdefault(key, key)
        root = key
        while self._parent[root] != root:
            root = self._parent[root]
        while self._parent[key] != root:
            self._parent[key], key = root, self._parent[key]
        return root

    def union(self, first: str, second: str) -> None:
        low, high = sorted((self.find(first), self.find(second)))
        self._parent[high] = low


def find_leaks(splits: Mapping[str, Sequence[Trajectory]]) -> list[Leak]:
    owners: dict[tuple[str, str], set[str]] = {}
    for name, records in splits.items():
        for record in records:
            for key in group_keys(record):
                kind, _, identifier = key.partition(":")
                owners.setdefault((kind, identifier), set()).add(name)
    return [
        Leak(kind, identifier, tuple(sorted(names)))
        for (kind, identifier), names in sorted(owners.items())
        if len(names) > 1
    ]


def _check_arguments(
    held_out_fraction: float, validation_fraction: float, cutoff: datetime.datetime | None
) -> None:
    for name, value in (("held-out", held_out_fraction), ("validation", validation_fraction)):
        if not 0.0 <= value < 1.0:
            raise SplitError(f"the {name} fraction must be at least 0 and below 1")
    if held_out_fraction + validation_fraction >= 1.0:
        raise SplitError("the held-out and validation fractions must leave room for training")
    if cutoff is not None and cutoff.tzinfo is None:
        raise SplitError("the cutoff needs a time zone")


def _groups(records: Sequence[Trajectory]) -> dict[str, list[Trajectory]]:
    components = _Components()
    for record in records:
        keys = group_keys(record)
        components.find(keys[0])
        for other in keys[1:]:
            components.union(keys[0], other)
    members: dict[str, list[Trajectory]] = {}
    for record in records:
        members.setdefault(components.find(group_keys(record)[0]), []).append(record)
    return members


def _created(record: Trajectory) -> datetime.datetime:
    if record.identity.created_at is None:
        raise SplitError(f"trajectory {record.id!r} has no created_at, so the cutoff cannot apply")
    return record.identity.created_at


def _forced(members: Mapping[str, Sequence[Trajectory]], cutoff: datetime.datetime) -> list[str]:
    forced = []
    for root, group in members.items():
        times = [_created(record) for record in group]
        if max(times) >= cutoff:
            forced.append(root)
    return sorted(forced)


def _assign(
    members: Mapping[str, Sequence[Trajectory]],
    forced: Sequence[str],
    free: Sequence[str],
    targets: tuple[int, int],
) -> dict[str, list[str]]:
    validation_target, held_target = targets
    chosen: dict[str, list[str]] = {TRAIN: [], VALIDATION: [], HELD_OUT: list(forced)}
    sizes = {TRAIN: 0, VALIDATION: 0, HELD_OUT: sum(len(members[root]) for root in forced)}
    for root in free:
        if sizes[HELD_OUT] < held_target:
            target = HELD_OUT
        elif sizes[VALIDATION] < validation_target:
            target = VALIDATION
        else:
            target = TRAIN
        chosen[target].append(root)
        sizes[target] += len(members[root])
    return chosen


def _check_coverage(
    chosen: Mapping[str, Sequence[str]],
    groups: int,
    held_out_fraction: float,
    validation_fraction: float,
) -> None:
    if not chosen[TRAIN]:
        raise SplitError(
            f"there are {groups} groups, too few to leave any training data "
            "after the held-out and validation shares"
        )
    if held_out_fraction > 0 and not chosen[HELD_OUT]:
        raise SplitError("no group is left for the held-out split")
    if validation_fraction > 0 and not chosen[VALIDATION]:
        raise SplitError("no group is left for the validation split")


def split_records(
    records: Sequence[Trajectory],
    *,
    seed: int,
    held_out_fraction: float,
    validation_fraction: float = 0.0,
    cutoff: datetime.datetime | None = None,
) -> SplitResult:
    _check_arguments(held_out_fraction, validation_fraction, cutoff)
    if not records:
        raise SplitError("there are no trajectories to split")
    members = _groups(records)
    forced = [] if cutoff is None else _forced(members, cutoff)
    free = sorted(set(members) - set(forced))
    random.Random(seed).shuffle(free)
    targets = (round(len(records) * validation_fraction), round(len(records) * held_out_fraction))
    chosen = _assign(members, forced, free, targets)
    _check_coverage(chosen, len(members), held_out_fraction, validation_fraction)
    splits = {
        name: tuple(record for root in sorted(roots) for record in members[root])
        for name, roots in chosen.items()
    }
    leaks = find_leaks(splits)
    if leaks:
        shown = ", ".join(f"{leak.kind} {leak.id!r}" for leak in leaks[:5])
        raise SplitError(f"the split leaks: {shown}")
    return SplitResult(
        splits=splits,
        groups={name: tuple(sorted(roots)) for name, roots in chosen.items()},
        forced_by_cutoff=sum(len(members[root]) for root in forced),
    )
