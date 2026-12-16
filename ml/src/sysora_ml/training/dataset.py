import random
from collections.abc import Sequence
from dataclasses import dataclass

from ..teacher.files import describe
from ..teacher.scores import soft_target
from .labels import LabelRule
from .runs import Run
from .windows import DEFAULT_CAPACITY, FeatureKey, replay_windows

MIN_GROUP = 3


class DatasetError(ValueError):
    pass


@dataclass(frozen=True)
class Example:
    run: str
    at: int
    windows: tuple[tuple[float, ...], ...]
    positive: bool
    teacher: float | None = None


@dataclass(frozen=True)
class RunStats:
    name: str
    rounds: int
    ready: int
    unlabeled: int
    positives: int
    negatives: int
    truncated: bool


@dataclass(frozen=True)
class Dataset:
    features: tuple[FeatureKey, ...]
    window: int
    interval_ms: int
    examples: tuple[Example, ...]
    runs: tuple[RunStats, ...]
    hosts: int | None = None
    teacher: str | None = None

    @property
    def positives(self) -> int:
        return sum(1 for example in self.examples if example.positive)

    @property
    def negatives(self) -> int:
        return len(self.examples) - self.positives


def build_dataset(
    runs: Sequence[Run],
    features: Sequence[FeatureKey],
    *,
    window: int,
    rule: LabelRule,
    capacity: int = DEFAULT_CAPACITY,
) -> Dataset:
    if not runs:
        raise DatasetError("at least one run is needed")
    names = [run.name for run in runs]
    if len(set(names)) != len(names):
        raise DatasetError("run names must be unique")
    intervals = {run.trace.header.interval_ms for run in runs}
    if len(intervals) != 1:
        found = ", ".join(f"{value} ms" for value in sorted(intervals))
        raise DatasetError(
            f"the runs were recorded at different intervals ({found}), and a model is only "
            "valid at the interval it was trained for"
        )
    interval_ms = intervals.pop()
    examples: list[Example] = []
    stats: list[RunStats] = []
    for run in runs:
        observations = list(
            replay_windows(
                run.trace.ticks,
                features,
                window=window,
                interval_ms=interval_ms,
                capacity=capacity,
            )
        )
        labels = rule.label(run, [observation.at for observation in observations])
        taught = run.teacher.scores if run.teacher is not None else {}
        positives = negatives = unlabeled = 0
        for observation, label in zip(observations, labels, strict=True):
            if label is None:
                unlabeled += 1
                continue
            positives += label
            negatives += not label
            score = taught.get(observation.at)
            examples.append(
                Example(
                    run.name,
                    observation.at,
                    observation.windows,
                    label,
                    None if score is None else soft_target(score),
                )
            )
        stats.append(
            RunStats(
                name=run.name,
                rounds=len(run.trace.ticks),
                ready=len(observations),
                unlabeled=unlabeled,
                positives=positives,
                negatives=negatives,
                truncated=run.trace.truncated,
            )
        )
    hosts = [run.trace.header.resource.get("host.name") for run in runs]
    teachers = [run.teacher for run in runs if run.teacher is not None]
    return Dataset(
        features=tuple(features),
        window=window,
        interval_ms=interval_ms,
        examples=tuple(examples),
        runs=tuple(stats),
        hosts=len({name or "" for name in hosts}) if any(hosts) else None,
        teacher=describe(teachers) if teachers else None,
    )


@dataclass(frozen=True)
class Assignment:
    train: tuple[str, ...]
    validation: tuple[str, ...]
    test: tuple[str, ...]


def _share(count: int, fraction: float, floor: int) -> int:
    return max(floor, round(count * fraction)) if count >= MIN_GROUP else 0


def assign_runs(
    stats: Sequence[RunStats],
    *,
    validation: Sequence[str] = (),
    test: Sequence[str] = (),
    fractions: tuple[float, float] = (0.2, 0.2),
    seed: int = 0,
) -> Assignment:
    known = {item.name for item in stats}
    chosen = [*validation, *test]
    missing = sorted(set(chosen) - known)
    if missing:
        raise DatasetError(f"unknown runs: {', '.join(missing)}")
    if len(set(chosen)) != len(chosen):
        raise DatasetError("a run cannot be in two splits")
    if validation or test:
        train = tuple(item.name for item in stats if item.name not in chosen)
        return Assignment(train, tuple(validation), tuple(test))
    generator = random.Random(seed)
    train_names: list[str] = []
    validation_names: list[str] = []
    test_names: list[str] = []
    for members in (
        [item.name for item in stats if item.positives > 0],
        [item.name for item in stats if item.positives == 0],
    ):
        group = sorted(members)
        generator.shuffle(group)
        held_validation = _share(len(group), fractions[0], 1)
        held_test = _share(len(group), fractions[1], 1)
        validation_names += group[:held_validation]
        test_names += group[held_validation : held_validation + held_test]
        train_names += group[held_validation + held_test :]
    return Assignment(
        tuple(sorted(train_names)), tuple(sorted(validation_names)), tuple(sorted(test_names))
    )


def select(dataset: Dataset, runs: Sequence[str]) -> tuple[Example, ...]:
    wanted = set(runs)
    return tuple(example for example in dataset.examples if example.run in wanted)


def check_split(name: str, examples: Sequence[Example]) -> None:
    positives = sum(1 for example in examples if example.positive)
    if positives == 0:
        raise DatasetError(f"the {name} split has no positive example")
    if positives == len(examples):
        raise DatasetError(f"the {name} split has no negative example")
