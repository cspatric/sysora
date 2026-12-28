from collections import Counter
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path

from ..provenance import DEFAULT_ALLOWED_TERMS
from ..trajectories.contamination import build_index
from ..trajectories.gates import GatePolicy, apply_gates, rejection_counts
from ..trajectories.reader import read_records
from ..trajectories.record import Trajectory
from ..trajectories.split import find_leaks
from .config import DataConfig, LmConfig
from .template import ChatTemplate, Tokenizer, segments, template_for

RESTRICTED_TERMS = "open-weights-restricted"
SOURCE_HARD = "hard"
SOURCE_TEACHER = "teacher"
SKIP_TOO_LONG = "too_long"
SKIP_UNTRAINED = "no_trained_tokens"
SKIP_UNPAIRED = "unpaired"
SKIP_PROMPT = "different_prompt"
MAXIMUM_LISTED_LEAKS = 5


class DataError(ValueError):
    pass


@dataclass(frozen=True)
class Example:
    id: str
    task_id: str
    input_ids: tuple[int, ...]
    loss_mask: tuple[int, ...]
    source: str = SOURCE_HARD
    weight: float = 1.0

    @property
    def length(self) -> int:
        return len(self.input_ids)

    @property
    def trained(self) -> int:
        return sum(self.loss_mask[1:])


@dataclass(frozen=True)
class Preference:
    task_id: str
    chosen: Example
    rejected: Example


@dataclass(frozen=True)
class Dataset:
    train: tuple[Trajectory, ...]
    validation: tuple[Trajectory, ...]
    teacher: tuple[Trajectory, ...]


@dataclass(frozen=True)
class TrainingData:
    train: tuple[Example, ...]
    validation: tuple[Example, ...]
    train_pairs: tuple[Preference, ...]
    validation_pairs: tuple[Preference, ...]
    skipped: Mapping[str, int]


def gate_policy(data: DataConfig) -> GatePolicy:
    if data.allow_restricted_terms:
        return GatePolicy(allowed_terms=DEFAULT_ALLOWED_TERMS | {RESTRICTED_TERMS})
    return GatePolicy()


def load_gated(path: Path, purpose: str, data: DataConfig) -> tuple[Trajectory, ...]:
    records = read_records(path)
    if not records:
        raise DataError(f"{path} holds no trajectory")
    index = build_index(data.references, data.ngram, data.overlap) if data.references else None
    result = apply_gates(records, purpose, gate_policy(data), index)
    if result.rejected:
        counts = ", ".join(
            f"{gate} {count}" for gate, count in sorted(rejection_counts(result.rejected).items())
        )
        first = result.rejected[0]
        raise DataError(
            f"{len(result.rejected)} of {len(records)} trajectories in {path} fail the {purpose} "
            f"gates ({counts}); the first is {first.id}: {first.rejections[0].reason}; "
            "run sysora-ml trajectories gates before training"
        )
    return tuple(records)


def _check_unique(groups: Sequence[tuple[Trajectory, ...]]) -> None:
    seen: set[str] = set()
    for group in groups:
        for record in group:
            if record.id in seen:
                raise DataError(f"the trajectory id {record.id} appears more than once")
            seen.add(record.id)


def _check_leaks(dataset: Dataset) -> None:
    if not dataset.validation:
        return
    leaks = find_leaks({"train": dataset.train + dataset.teacher, "validation": dataset.validation})
    if leaks:
        shown = ", ".join(f"{leak.kind} {leak.id}" for leak in leaks[:MAXIMUM_LISTED_LEAKS])
        raise DataError(f"the training and validation data share {len(leaks)} groups: {shown}")


def load_dataset(config: LmConfig) -> Dataset:
    train = load_gated(config.data.trajectories, config.purpose, config.data)
    validation: tuple[Trajectory, ...] = ()
    if config.data.validation is not None:
        validation = load_gated(config.data.validation, config.purpose, config.data)
    teacher: tuple[Trajectory, ...] = ()
    teacher_path = None if config.distillation is None else config.distillation.teacher_outputs
    if teacher_path is not None:
        teacher = load_gated(teacher_path, config.purpose, config.data)
    dataset = Dataset(train, validation, teacher)
    _check_unique([train, validation, teacher])
    _check_leaks(dataset)
    return dataset


def _encode(
    record: Trajectory,
    template: ChatTemplate,
    tokenizer: Tokenizer,
    max_length: int,
    overflow: str,
    source: str,
    weight: float,
) -> Example | str:
    ids: list[int] = []
    mask: list[int] = []
    for segment in segments(record, template):
        piece = tokenizer.encode(segment.text)
        ids.extend(piece)
        mask.extend([1 if segment.train else 0] * len(piece))
    if len(ids) > max_length:
        if overflow == "drop":
            return SKIP_TOO_LONG
        ids, mask = ids[:max_length], mask[:max_length]
    example = Example(record.id, record.identity.task_id, tuple(ids), tuple(mask), source, weight)
    return example if example.trained else SKIP_UNTRAINED


def build_examples(
    records: Sequence[Trajectory],
    template: ChatTemplate,
    tokenizer: Tokenizer,
    max_length: int,
    overflow: str,
    *,
    source: str = SOURCE_HARD,
    weight: float = 1.0,
) -> tuple[list[Example], Counter[str]]:
    examples: list[Example] = []
    skipped: Counter[str] = Counter()
    for record in records:
        found = _encode(record, template, tokenizer, max_length, overflow, source, weight)
        if isinstance(found, str):
            skipped[found] += 1
        else:
            examples.append(found)
    return examples, skipped


def preference_pairs(
    records: Sequence[Trajectory],
    template: ChatTemplate,
    tokenizer: Tokenizer,
    max_length: int,
    overflow: str,
    per_task: int,
) -> tuple[list[Preference], Counter[str]]:
    groups: dict[str, list[Trajectory]] = {}
    for record in sorted(records, key=lambda item: item.id):
        groups.setdefault(record.identity.task_id, []).append(record)
    pairs: list[Preference] = []
    skipped: Counter[str] = Counter()
    for task_id in sorted(groups):
        group = groups[task_id]
        chosen = [record for record in group if record.outcomes.accepted]
        rejected = [record for record in group if record.outcomes.failed]
        matched = list(zip(chosen, rejected, strict=False))[:per_task]
        skipped[SKIP_UNPAIRED] += len(group) - 2 * len(matched)
        for good, bad in matched:
            if good.task_text != bad.task_text:
                skipped[SKIP_PROMPT] += 1
                continue
            first = _encode(good, template, tokenizer, max_length, overflow, SOURCE_HARD, 1.0)
            second = _encode(bad, template, tokenizer, max_length, overflow, SOURCE_HARD, 1.0)
            if isinstance(first, Example) and isinstance(second, Example):
                pairs.append(Preference(task_id, first, second))
            else:
                skipped.update(item for item in (first, second) if isinstance(item, str))
    return pairs, skipped


def _weights(config: LmConfig) -> tuple[float, float]:
    distillation = config.distillation
    if distillation is None or distillation.mode != "outputs":
        return 1.0, 1.0
    return 1.0 - distillation.alpha, distillation.alpha


def build_training_data(config: LmConfig, dataset: Dataset, tokenizer: Tokenizer) -> TrainingData:
    template = template_for(config.data.template)
    limit, overflow = config.data.max_length, config.data.overflow
    skipped: Counter[str] = Counter()
    if config.method == "dpo":
        per_task = 1 if config.preference is None else config.preference.max_pairs_per_task
        train_pairs, first = preference_pairs(
            dataset.train, template, tokenizer, limit, overflow, per_task
        )
        validation_pairs, second = preference_pairs(
            dataset.validation, template, tokenizer, limit, overflow, per_task
        )
        skipped.update(first)
        skipped.update(second)
        return TrainingData((), (), tuple(train_pairs), tuple(validation_pairs), dict(skipped))
    hard_weight, teacher_weight = _weights(config)
    train, first = build_examples(
        dataset.train, template, tokenizer, limit, overflow, source=SOURCE_HARD, weight=hard_weight
    )
    teacher, second = build_examples(
        dataset.teacher,
        template,
        tokenizer,
        limit,
        overflow,
        source=SOURCE_TEACHER,
        weight=teacher_weight,
    )
    validation, third = build_examples(dataset.validation, template, tokenizer, limit, overflow)
    for counts in (first, second, third):
        skipped.update(counts)
    return TrainingData(tuple(train + teacher), tuple(validation), (), (), dict(skipped))
