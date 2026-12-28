import re
import tomllib
from dataclasses import dataclass
from pathlib import Path

from ..provenance import IDENTIFIER, NEVER_TRAINABLE_TERMS, TERMS, is_license_like
from ..strict import Problems, Section

CONFIG_SCHEMA = 1
METHODS = ("sft", "qlora", "distill", "dpo")
TEMPLATES = ("chatml", "plain")
COUNTERS = ("bytes", "words", "chars4")
OVERFLOWS = ("drop", "truncate")
SCHEDULERS = ("cosine", "linear", "constant")
ATTENTIONS = ("sdpa", "eager", "flash_attention_2")
NORMALIZATIONS = ("token", "sequence")
COMPUTE_DTYPES = ("bfloat16", "float16", "float32")
QUANTIZATION_TYPES = ("nf4", "fp4")
DISTILLATION_MODES = ("outputs", "logits")
PREFERENCE_LOSSES = ("sigmoid", "ipo")
REFERENCES = ("adapter-disabled", "frozen-copy")
REVISION = re.compile(r"[0-9a-f]{40}")
REPOSITORY = re.compile(r"[A-Za-z0-9][A-Za-z0-9._\-]{0,95}/[A-Za-z0-9][A-Za-z0-9._\-]{0,95}")
MODULE_NAME = re.compile(r"[A-Za-z_][A-Za-z0-9_.]{0,63}")
MAXIMUM_CONFIG_BYTES = 262_144
MAXIMUM_SEQUENCE = 1_048_576
MAXIMUM_TARGET_MODULES = 32
MAXIMUM_REFERENCES = 64


class ConfigError(ValueError):
    pass


@dataclass(frozen=True)
class BaseModel:
    repository: str
    revision: str
    license: str


@dataclass(frozen=True)
class DataConfig:
    trajectories: Path
    validation: Path | None
    card: Path
    template: str
    max_length: int
    overflow: str
    packing: bool
    token_counter: str
    allow_restricted_terms: bool
    references: tuple[Path, ...]
    ngram: int
    overlap: float


@dataclass(frozen=True)
class TrainingConfig:
    epochs: int
    batch_size: int
    gradient_accumulation: int
    learning_rate: float
    weight_decay: float
    warmup_ratio: float
    scheduler: str
    max_grad_norm: float
    loss_normalization: str
    bf16: bool
    attention: str
    gradient_checkpointing: bool


@dataclass(frozen=True)
class LoraConfig:
    rank: int
    alpha: int
    dropout: float
    target_modules: tuple[str, ...]


@dataclass(frozen=True)
class QuantizationConfig:
    bits: int
    quant_type: str
    double_quant: bool
    compute_dtype: str


@dataclass(frozen=True)
class TeacherModel:
    repository: str
    revision: str
    license: str
    terms: str


@dataclass(frozen=True)
class DistillationConfig:
    mode: str
    temperature: float
    alpha: float
    teacher_outputs: Path | None
    teacher_model: TeacherModel | None


@dataclass(frozen=True)
class PreferenceConfig:
    loss: str
    beta: float
    reference: str
    max_pairs_per_task: int


@dataclass(frozen=True)
class ModelShape:
    layers: int
    hidden_size: int
    intermediate_size: int
    vocab_size: int
    attention_heads: int
    kv_heads: int
    tie_embeddings: bool


@dataclass(frozen=True)
class LmConfig:
    method: str
    name: str
    seed: int
    base_model: BaseModel
    data: DataConfig
    training: TrainingConfig
    lora: LoraConfig | None
    quantization: QuantizationConfig | None
    distillation: DistillationConfig | None
    preference: PreferenceConfig | None
    shape: ModelShape | None
    directory: Path

    @property
    def purpose(self) -> str:
        return "preference" if self.method == "dpo" else "sft"


def _repository(table: Section, key: str) -> str:
    return table.pattern(key, REPOSITORY, "a Hugging Face repository such as owner/name")


def revision_of(table: Section) -> str:
    found = table.text("revision")
    if found and not REVISION.fullmatch(found):
        table.problems.add(
            f"{table.name('revision')} must be a full 40-character lowercase commit id, "
            "never a branch, a tag or an abbreviation"
        )
        return ""
    return found


def license_of(table: Section) -> str:
    found = table.text("license", limit=256)
    if found and not is_license_like(found):
        table.problems.add(f"{table.name('license')} must be an SPDX expression or LicenseRef-*")
        return ""
    return found


def _path(table: Section, key: str, base: Path) -> Path:
    return _resolve(table.text(key, limit=1_024), base, table, key)


def _optional_path(table: Section, key: str, base: Path) -> Path | None:
    found = table.optional_text(key, limit=1_024)
    return None if found is None else _resolve(found, base, table, key)


def _resolve(text: str, base: Path, table: Section, key: str) -> Path:
    if "\0" in text:
        table.problems.add(f"{table.name(key)} holds a NUL character")
        return base
    path = Path(text)
    return path if path.is_absolute() else base / path


def _base_model(root: Section) -> BaseModel:
    table = root.table("base_model")
    return BaseModel(_repository(table, "repository"), revision_of(table), license_of(table))


def _data(root: Section, base: Path) -> DataConfig:
    table = root.table("data")
    references = table.optional_strings("references", items=MAXIMUM_REFERENCES, length=1_024)
    return DataConfig(
        trajectories=_path(table, "trajectories", base),
        validation=_optional_path(table, "validation", base),
        card=_path(table, "card", base),
        template=table.choice("template", TEMPLATES),
        max_length=table.integer("max_length", minimum=16, maximum=MAXIMUM_SEQUENCE),
        overflow=_default(table.optional_choice("overflow", OVERFLOWS), "drop"),
        packing=table.optional_flag("packing", False),
        token_counter=_default(table.optional_choice("token_counter", COUNTERS), "bytes"),
        allow_restricted_terms=table.optional_flag("allow_restricted_terms", False),
        references=tuple(
            base / item if not Path(item).is_absolute() else Path(item) for item in references or ()
        ),
        ngram=table.optional_integer("ngram", minimum=1, maximum=64) or 5,
        overlap=_default_number(
            table.optional_number("overlap", minimum=0.0, maximum=1.0, exclusive=True), 0.8
        ),
    )


def _default(value: str | None, fallback: str) -> str:
    return fallback if value is None else value


def _default_number(value: float | None, fallback: float) -> float:
    return fallback if value is None else value


def _training(root: Section) -> TrainingConfig:
    table = root.table("training")
    return TrainingConfig(
        epochs=table.integer("epochs", minimum=1, maximum=1_000),
        batch_size=table.integer("batch_size", minimum=1, maximum=4_096),
        gradient_accumulation=table.optional_integer(
            "gradient_accumulation", minimum=1, maximum=4_096
        )
        or 1,
        learning_rate=table.number("learning_rate", minimum=0.0, maximum=1.0, exclusive=True),
        weight_decay=_default_number(
            table.optional_number("weight_decay", minimum=0.0, maximum=1.0), 0.0
        ),
        warmup_ratio=_default_number(
            table.optional_number("warmup_ratio", minimum=0.0, maximum=0.5), 0.0
        ),
        scheduler=_default(table.optional_choice("scheduler", SCHEDULERS), "cosine"),
        max_grad_norm=_default_number(
            table.optional_number("max_grad_norm", minimum=0.0, maximum=1_000.0, exclusive=True),
            1.0,
        ),
        loss_normalization=_default(
            table.optional_choice("loss_normalization", NORMALIZATIONS), "token"
        ),
        bf16=table.optional_flag("bf16", True),
        attention=_default(table.optional_choice("attention", ATTENTIONS), "sdpa"),
        gradient_checkpointing=table.optional_flag("gradient_checkpointing", True),
    )


def _lora(root: Section) -> LoraConfig | None:
    table = root.optional_table("lora")
    if table is None:
        return None
    modules = table.strings(
        "target_modules", items=MAXIMUM_TARGET_MODULES, length=64, unique=True, allow_empty=False
    )
    for module in modules:
        if not MODULE_NAME.fullmatch(module):
            table.problems.add(
                f"{table.name('target_modules')} has the name {module!r}, which is not valid"
            )
    return LoraConfig(
        rank=table.integer("rank", minimum=1, maximum=1_024),
        alpha=table.integer("alpha", minimum=1, maximum=4_096),
        dropout=_default_number(table.optional_number("dropout", minimum=0.0, maximum=0.9), 0.0),
        target_modules=modules,
    )


def _quantization(root: Section) -> QuantizationConfig | None:
    table = root.optional_table("quantization")
    if table is None:
        return None
    return QuantizationConfig(
        bits=table.integer("bits", minimum=4, maximum=4),
        quant_type=_default(table.optional_choice("type", QUANTIZATION_TYPES), "nf4"),
        double_quant=table.optional_flag("double_quant", True),
        compute_dtype=_default(table.optional_choice("compute_dtype", COMPUTE_DTYPES), "bfloat16"),
    )


def _teacher_model(table: Section | None) -> TeacherModel | None:
    if table is None:
        return None
    terms = table.choice("terms", TERMS)
    if terms in NEVER_TRAINABLE_TERMS:
        table.problems.add(
            f"{table.name('terms')} is {terms}, so the teacher cannot be distilled from"
        )
    return TeacherModel(
        _repository(table, "repository"), revision_of(table), license_of(table), terms
    )


def _distillation(root: Section, base: Path) -> DistillationConfig | None:
    table = root.optional_table("distillation")
    if table is None:
        return None
    mode = table.choice("mode", DISTILLATION_MODES)
    outputs = _optional_path(table, "teacher_outputs", base)
    teacher = _teacher_model(table.optional_table("teacher_model"))
    if mode == "outputs" and outputs is None:
        table.problems.add(f"{table.path} needs teacher_outputs in the outputs mode")
    if mode == "logits" and teacher is None:
        table.problems.add(f"{table.path} needs a teacher_model in the logits mode")
    if mode == "logits" and outputs is not None:
        table.problems.add(f"{table.name('teacher_outputs')} belongs to the outputs mode")
    return DistillationConfig(
        mode=mode,
        temperature=table.number("temperature", minimum=0.0, maximum=100.0, exclusive=True),
        alpha=table.number("alpha", minimum=0.0, maximum=1.0),
        teacher_outputs=outputs,
        teacher_model=teacher,
    )


def _preference(root: Section) -> PreferenceConfig | None:
    table = root.optional_table("preference")
    if table is None:
        return None
    return PreferenceConfig(
        loss=table.choice("loss", PREFERENCE_LOSSES),
        beta=table.number("beta", minimum=0.0, maximum=100.0, exclusive=True),
        reference=table.choice("reference", REFERENCES),
        max_pairs_per_task=table.optional_integer("max_pairs_per_task", minimum=1, maximum=64) or 1,
    )


def _shape(root: Section) -> ModelShape | None:
    table = root.optional_table("model_shape")
    if table is None:
        return None
    heads = table.integer("attention_heads", minimum=1, maximum=1_024)
    kv_heads = table.optional_integer("kv_heads", minimum=1, maximum=1_024) or heads
    if heads % kv_heads:
        table.problems.add(f"{table.name('kv_heads')} must divide attention_heads")
    hidden = table.integer("hidden_size", minimum=1, maximum=1_048_576)
    if hidden % heads:
        table.problems.add(f"{table.name('hidden_size')} must be a multiple of attention_heads")
    return ModelShape(
        layers=table.integer("layers", minimum=1, maximum=1_024),
        hidden_size=hidden,
        intermediate_size=table.integer("intermediate_size", minimum=1, maximum=16_777_216),
        vocab_size=table.integer("vocab_size", minimum=2, maximum=4_194_304),
        attention_heads=heads,
        kv_heads=kv_heads,
        tie_embeddings=table.optional_flag("tie_embeddings", False),
    )


def _check_method(
    method: str,
    tables: dict[str, object | None],
    problems: Problems,
) -> None:
    owners = {"quantization": "qlora", "distillation": "distill", "preference": "dpo"}
    for name, owner in owners.items():
        present = tables[name] is not None
        if method == owner and not present:
            problems.add(f"the method {method} needs a [{name}] table")
        if method and method != owner and present:
            problems.add(f"the method {method} does not take a [{name}] table")
    if method == "qlora" and tables["lora"] is None:
        problems.add("the method qlora needs a [lora] table")
    found = tables["preference"]
    disabled = isinstance(found, PreferenceConfig) and found.reference == "adapter-disabled"
    if disabled and tables["lora"] is None:
        problems.add("preference.reference adapter-disabled needs a [lora] table")


def parse_config(raw: object, directory: Path, expected: str | None = None) -> LmConfig:
    problems = Problems()
    root = Section(raw, "", problems)
    schema = root.integer("schema")
    if root.has("schema") and schema != CONFIG_SCHEMA:
        problems.add(f"schema is {schema}, this reader supports {CONFIG_SCHEMA}")
    method = root.choice("method", METHODS)
    if expected is not None and method and method != expected:
        problems.add(f"method is {method}, and the command is {expected}")
    name = root.pattern("name", IDENTIFIER, "a plain name")
    seed = root.integer("seed", maximum=2**63 - 1)
    base_model = _base_model(root)
    data = _data(root, directory)
    training = _training(root)
    lora = _lora(root)
    quantization = _quantization(root)
    distillation = _distillation(root, directory)
    preference = _preference(root)
    shape = _shape(root)
    tables: dict[str, object | None] = {
        "lora": lora,
        "quantization": quantization,
        "distillation": distillation,
        "preference": preference,
    }
    _check_method(method, tables, problems)
    if data.packing and training.attention != "flash_attention_2":
        problems.add("data.packing needs training.attention to be flash_attention_2")
    if data.packing and method == "dpo":
        problems.add("data.packing is not supported by dpo")
    if data.packing and distillation is not None and distillation.mode == "outputs":
        problems.add("data.packing is not supported with the outputs distillation mode")
    root.finish()
    problems.raise_if_any(ConfigError)
    return LmConfig(
        method,
        name,
        seed,
        base_model,
        data,
        training,
        lora,
        quantization,
        distillation,
        preference,
        shape,
        directory,
    )


def check_files(config: LmConfig, *, dry_run: bool) -> None:
    problems = Problems()
    wanted = [("data.trajectories", config.data.trajectories)]
    if config.data.validation is not None:
        wanted.append(("data.validation", config.data.validation))
    wanted += [("data.references", path) for path in config.data.references]
    if config.distillation is not None and config.distillation.teacher_outputs is not None:
        wanted.append(("distillation.teacher_outputs", config.distillation.teacher_outputs))
    if not dry_run:
        wanted.append(("data.card", config.data.card))
    for name, path in wanted:
        if not path.is_file():
            problems.add(f"{name} names {str(path)!r}, which is not a file")
    problems.raise_if_any(ConfigError)


def load_config(path: Path, expected: str | None = None, *, dry_run: bool = False) -> LmConfig:
    try:
        if path.stat().st_size > MAXIMUM_CONFIG_BYTES:
            raise ConfigError(f"{path} is larger than {MAXIMUM_CONFIG_BYTES} bytes")
        raw = tomllib.loads(path.read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as error:
        raise ConfigError(f"{path} cannot be read: {error}") from error
    except RecursionError as error:
        raise ConfigError(f"{path} nests too deeply") from error
    config = parse_config(raw, path.resolve().parent, expected)
    check_files(config, dry_run=dry_run)
    return config
