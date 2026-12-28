from collections.abc import Mapping
from dataclasses import dataclass

from .backend import availability, required_packages
from .batching import epoch_order, packed_row_count, steps_per_epoch
from .card import check_card
from .config import BaseModel, LmConfig, TeacherModel
from .examples import Dataset, TrainingData, build_training_data, gate_policy, load_dataset
from .memory import ESTIMATE_NOTICE, GIBIBYTE, MemoryEstimate, estimate_qlora_memory
from .template import CountingTokenizer, counter_for


@dataclass(frozen=True)
class Plan:
    method: str
    name: str
    seed: int
    base_model: BaseModel
    teacher: TeacherModel | None
    template: str
    token_counter: str
    max_length: int
    overflow: str
    packing: bool
    gates: tuple[str, ...]
    allowed_terms: tuple[str, ...]
    records: int
    validation_records: int
    teacher_records: int
    examples: int
    validation_examples: int
    pairs: int
    validation_pairs: int
    skipped: Mapping[str, int]
    tokens: int
    trained_tokens: int
    longest: int
    rows_per_epoch: int
    epochs: int
    batch_size: int
    gradient_accumulation: int
    steps_per_epoch: int
    total_steps: int
    memory: MemoryEstimate | None
    memory_note: str
    card: str
    card_found: bool
    backend: Mapping[str, bool]


def _gates(config: LmConfig) -> tuple[str, ...]:
    names = ["privacy", "terms", "license", "poisoning"]
    if config.data.references:
        names.append("contamination")
    return tuple(names)


def _sizes(config: LmConfig, data: TrainingData) -> tuple[list[int], int]:
    if config.method == "dpo":
        lengths = [pair.chosen.length + pair.rejected.length for pair in data.train_pairs]
        trained = sum(pair.chosen.trained + pair.rejected.trained for pair in data.train_pairs)
        return lengths, trained
    return [item.length for item in data.train], sum(item.trained for item in data.train)


def _rows(config: LmConfig, lengths: list[int]) -> int:
    if not config.data.packing:
        return len(lengths)
    order = epoch_order(len(lengths), config.seed, 0)
    return packed_row_count([lengths[index] for index in order], config.data.max_length)


def _memory(config: LmConfig) -> tuple[MemoryEstimate | None, str]:
    if config.method != "qlora":
        return None, "only provided for qlora"
    if config.shape is None or config.lora is None or config.quantization is None:
        return None, "not computed, add a [model_shape] table to the configuration"
    estimate = estimate_qlora_memory(
        config.shape, config.lora, config.quantization, config.training, config.data.max_length
    )
    return estimate, ESTIMATE_NOTICE


def make_plan(config: LmConfig, dataset: Dataset, data: TrainingData) -> Plan:
    lengths, trained = _sizes(config, data)
    rows = _rows(config, lengths)
    per_epoch = steps_per_epoch(
        rows, config.training.batch_size, config.training.gradient_accumulation
    )
    memory, note = _memory(config)
    return Plan(
        method=config.method,
        name=config.name,
        seed=config.seed,
        base_model=config.base_model,
        teacher=None if config.distillation is None else config.distillation.teacher_model,
        template=config.data.template,
        token_counter=config.data.token_counter,
        max_length=config.data.max_length,
        overflow=config.data.overflow,
        packing=config.data.packing,
        gates=_gates(config),
        allowed_terms=tuple(sorted(gate_policy(config.data).allowed_terms)),
        records=len(dataset.train),
        validation_records=len(dataset.validation),
        teacher_records=len(dataset.teacher),
        examples=len(data.train),
        validation_examples=len(data.validation),
        pairs=len(data.train_pairs),
        validation_pairs=len(data.validation_pairs),
        skipped=dict(data.skipped),
        tokens=sum(lengths),
        trained_tokens=trained,
        longest=max(lengths, default=0),
        rows_per_epoch=rows,
        epochs=config.training.epochs,
        batch_size=config.training.batch_size,
        gradient_accumulation=config.training.gradient_accumulation,
        steps_per_epoch=per_epoch,
        total_steps=per_epoch * config.training.epochs,
        memory=memory,
        memory_note=note,
        card=str(config.data.card),
        card_found=config.data.card.is_file(),
        backend=availability(required_packages(config)),
    )


def build_plan(config: LmConfig) -> Plan:
    if config.data.card.is_file():
        check_card(config)
    dataset = load_dataset(config)
    tokenizer = CountingTokenizer(counter_for(config.data.token_counter))
    return make_plan(config, dataset, build_training_data(config, dataset, tokenizer))


def _gib(value: int) -> str:
    return f"{value / GIBIBYTE:.2f} GiB"


def render_plan(plan: Plan, *, dry_run: bool) -> str:
    status = (
        "dry run: no model was loaded, nothing was downloaded and no training ran"
        if dry_run
        else "plan for a training run"
    )
    base = plan.base_model
    lines = [
        f"sysora-ml lm {plan.method}: {status}",
        f"name: {plan.name}",
        f"seed: {plan.seed}",
        f"base model: {base.repository} at {base.revision} (license {base.license})",
    ]
    if plan.teacher is not None:
        teacher = plan.teacher
        lines.append(
            f"teacher model: {teacher.repository} at {teacher.revision} "
            f"(license {teacher.license}, terms {teacher.terms})"
        )
    lines += [
        f"data: {plan.records} training trajectories, {plan.validation_records} validation, "
        f"{plan.teacher_records} from the teacher",
        f"gates applied before loading: {', '.join(plan.gates)}",
        f"terms allowed: {', '.join(plan.allowed_terms)}",
        f"template: {plan.template}, maximum length {plan.max_length} ({plan.overflow} on overflow)"
        f"{', packed' if plan.packing else ''}",
        f"examples: {plan.examples} training, {plan.validation_examples} validation, "
        f"{plan.pairs} training pairs, {plan.validation_pairs} validation pairs",
        f"skipped: {_skips(plan.skipped)}",
        f"tokens counted by {plan.token_counter} (a counting function, not the tokenizer, so "
        f"only an estimate): {plan.tokens} in total, {plan.trained_tokens} trained, "
        f"longest sequence {plan.longest}",
        f"steps: {plan.rows_per_epoch} rows per epoch, batch {plan.batch_size} x "
        f"accumulation {plan.gradient_accumulation}, {plan.steps_per_epoch} steps per epoch, "
        f"{plan.epochs} epochs, {plan.total_steps} steps in total",
        _memory_line(plan),
        f"data card: {plan.card} "
        f"({'found and valid' if plan.card_found else 'not found, a real run needs it'})",
        "backend packages: "
        + ", ".join(
            f"{name} {'installed' if found else 'missing'}" for name, found in plan.backend.items()
        ),
    ]
    return "\n".join(lines) + "\n"


def _skips(skipped: Mapping[str, int]) -> str:
    if not skipped:
        return "none"
    return ", ".join(f"{reason} {count}" for reason, count in sorted(skipped.items()))


def _memory_line(plan: Plan) -> str:
    if plan.memory is None:
        return f"memory estimate: unavailable, {plan.memory_note}"
    parts = ", ".join(f"{label} {_gib(size)}" for label, size in plan.memory.components())
    return f"memory estimate: {_gib(plan.memory.total_bytes)} ({parts}). {plan.memory_note}"


def plan_document(plan: Plan) -> dict[str, object]:
    memory: dict[str, object] | None = None
    if plan.memory is not None:
        memory = {
            "total_bytes": plan.memory.total_bytes,
            "adapter_parameters": plan.memory.adapter_parameters,
            "components": dict(plan.memory.components()),
            "note": plan.memory_note,
        }
    teacher = None
    if plan.teacher is not None:
        teacher = {
            "repository": plan.teacher.repository,
            "revision": plan.teacher.revision,
            "license": plan.teacher.license,
            "terms": plan.teacher.terms,
        }
    return {
        "method": plan.method,
        "name": plan.name,
        "seed": plan.seed,
        "base_model": {
            "repository": plan.base_model.repository,
            "revision": plan.base_model.revision,
            "license": plan.base_model.license,
        },
        "teacher_model": teacher,
        "data": {
            "records": plan.records,
            "validation_records": plan.validation_records,
            "teacher_records": plan.teacher_records,
            "gates": list(plan.gates),
            "allowed_terms": list(plan.allowed_terms),
            "card": plan.card,
            "card_found": plan.card_found,
        },
        "examples": {
            "training": plan.examples,
            "validation": plan.validation_examples,
            "training_pairs": plan.pairs,
            "validation_pairs": plan.validation_pairs,
            "skipped": dict(plan.skipped),
        },
        "sequence": {
            "template": plan.template,
            "max_length": plan.max_length,
            "overflow": plan.overflow,
            "packing": plan.packing,
        },
        "tokens": {
            "counter": plan.token_counter,
            "estimated": True,
            "total": plan.tokens,
            "trained": plan.trained_tokens,
            "longest": plan.longest,
        },
        "steps": {
            "rows_per_epoch": plan.rows_per_epoch,
            "epochs": plan.epochs,
            "batch_size": plan.batch_size,
            "gradient_accumulation": plan.gradient_accumulation,
            "per_epoch": plan.steps_per_epoch,
            "total": plan.total_steps,
        },
        "memory_estimate": memory,
        "memory_note": plan.memory_note,
        "backend": dict(plan.backend),
    }
