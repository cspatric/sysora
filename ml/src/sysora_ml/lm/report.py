import json
from collections.abc import Mapping
from dataclasses import asdict, dataclass, is_dataclass
from pathlib import Path

from .config import LmConfig
from .plan import Plan, plan_document

REPORT_SCHEMA = 1
REPORT_FILE = "report.json"
CARD_FILE = "MODEL_CARD.md"
NOT_TRAINED = (
    "No training ran. This report comes from a dry run: the configuration and the data were "
    "validated and a plan was computed, and no model was loaded, downloaded or changed."
)
EVALUATION_NOTE = (
    "No evaluation ran. Score a model with sysora-ml lm eval, which runs its patches against "
    "hidden tests."
)
OBLIGATIONS = (
    "Weights derived from the base model carry the obligations of its license. Keep the license "
    "text and the notices of the base model when redistributing them, state the changes made, "
    "and see docs/third-party-models.md before publishing anything."
)


class OutputExistsError(ValueError):
    pass


@dataclass(frozen=True)
class RunOutcome:
    steps: int
    epochs: int
    train_loss: float
    validation: Mapping[str, float]
    seconds: float
    device: str
    artifacts: tuple[str, ...]


def trained_statement(outcome: RunOutcome) -> str:
    return (
        f"A training run completed on {outcome.device}: {outcome.steps} steps over "
        f"{outcome.epochs} epochs in {outcome.seconds:.1f} seconds. Every figure about the run "
        "below comes from that run."
    )


def _plain(value: object) -> object:
    if is_dataclass(value) and not isinstance(value, type):
        return _plain(asdict(value))
    if isinstance(value, Path):
        return str(value)
    if isinstance(value, Mapping):
        return {str(key): _plain(item) for key, item in value.items()}
    if isinstance(value, list | tuple):
        return [_plain(item) for item in value]
    return value


def config_document(config: LmConfig) -> dict[str, object]:
    sections = {
        "training": config.training,
        "lora": config.lora,
        "quantization": config.quantization,
        "distillation": config.distillation,
        "preference": config.preference,
        "model_shape": config.shape,
    }
    return {name: _plain(section) for name, section in sections.items() if section is not None}


def report_document(config: LmConfig, plan: Plan, outcome: RunOutcome | None) -> dict[str, object]:
    return {
        "schema": REPORT_SCHEMA,
        "training_ran": outcome is not None,
        "statement": NOT_TRAINED if outcome is None else trained_statement(outcome),
        "config": config_document(config),
        "plan": plan_document(plan),
        "outcome": None if outcome is None else _plain(outcome),
        "evaluation": {"ran": False, "note": EVALUATION_NOTE},
    }


def _settings(config: LmConfig) -> list[str]:
    lines = []
    for name, section in config_document(config).items():
        lines.append(f"- {name}: {json.dumps(section, sort_keys=True)}")
    return lines


def model_card(config: LmConfig, plan: Plan, outcome: RunOutcome | None) -> str:
    base = plan.base_model
    lines = [
        f"# {plan.name}",
        "",
        "## Status",
        "",
        f"Training ran: {'yes' if outcome is not None else 'no'}.",
        "",
        NOT_TRAINED if outcome is None else trained_statement(outcome),
        "",
        "## Base model",
        "",
        f"- repository: {base.repository}",
        f"- revision: {base.revision}",
        f"- license: {base.license}",
        "",
        OBLIGATIONS,
        "",
        "## Method",
        "",
        f"- method: {plan.method}",
        f"- seed: {plan.seed}",
        f"- template: {plan.template}",
        *_settings(config),
    ]
    if plan.teacher is not None:
        teacher = plan.teacher
        lines += [
            f"- teacher: {teacher.repository} at {teacher.revision}, "
            f"license {teacher.license}, terms {teacher.terms}"
        ]
    lines += [
        "",
        "## Data",
        "",
        f"- data card: {plan.card}",
        f"- trajectories: {plan.records} training, {plan.validation_records} validation, "
        f"{plan.teacher_records} from the teacher",
        f"- gates applied: {', '.join(plan.gates)}",
        f"- terms allowed: {', '.join(plan.allowed_terms)}",
        f"- examples: {plan.examples} training, {plan.validation_examples} validation, "
        f"{plan.pairs} training pairs, {plan.validation_pairs} validation pairs",
        f"- tokens, estimated by counting {plan.token_counter}: {plan.tokens} in total, "
        f"{plan.trained_tokens} trained",
        "",
        "## Results",
        "",
    ]
    if outcome is None:
        lines.append("There are none: no training ran.")
    else:
        lines.append(f"- final training loss: {outcome.train_loss:.4f}")
        lines += [f"- validation {name}: {value:.4f}" for name, value in outcome.validation.items()]
        lines += [f"- artifact: {artifact}" for artifact in outcome.artifacts]
    lines += ["", "## Evaluation", "", EVALUATION_NOTE, ""]
    return "\n".join(lines)


def check_outputs(out: Path) -> None:
    for name in (REPORT_FILE, CARD_FILE):
        if (out / name).exists():
            raise OutputExistsError(
                f"{out / name} already exists, remove it or choose another --out"
            )


def write_outputs(out: Path, report: Mapping[str, object], card: str) -> tuple[Path, Path]:
    check_outputs(out)
    out.mkdir(parents=True, exist_ok=True)
    report_path = out / REPORT_FILE
    card_path = out / CARD_FILE
    report_path.write_text(json.dumps(report, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    card_path.write_text(card, encoding="utf-8")
    return report_path, card_path
