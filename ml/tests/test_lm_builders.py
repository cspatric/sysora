import copy
import json
from collections.abc import Mapping
from pathlib import Path
from typing import Any

from test_trajectories_builders import dataset_documents, document

REVISION = "0123456789abcdef0123456789abcdef01234567"
TEACHER_REVISION = "fedcba9876543210fedcba9876543210fedcba98"
CARD_FIXTURE = Path(__file__).parent / "fixtures" / "cards" / "trajectories.toml"


def toml_value(value: Any) -> str:
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, int | float):
        return repr(value)
    if isinstance(value, str):
        return json.dumps(value)
    if isinstance(value, list | tuple):
        return "[" + ", ".join(toml_value(item) for item in value) + "]"
    raise TypeError(f"cannot write {value!r}")


def toml_text(content: Mapping[str, Any], prefix: str = "") -> str:
    lines = [
        f"{key} = {toml_value(item)}" for key, item in content.items() if not isinstance(item, dict)
    ]
    for key, item in content.items():
        if isinstance(item, dict):
            lines.append("")
            lines.append(f"[{prefix}{key}]")
            lines.append(toml_text(item, f"{prefix}{key}."))
    return "\n".join(lines)


SHAPE = {
    "layers": 2,
    "hidden_size": 8,
    "intermediate_size": 16,
    "vocab_size": 32,
    "attention_heads": 2,
    "kv_heads": 1,
}


def config_document(method: str = "sft", **sections: Any) -> dict[str, Any]:
    found: dict[str, Any] = {
        "schema": 1,
        "method": method,
        "name": "example-run",
        "seed": 7,
        "base_model": {
            "repository": "example-org/example-model",
            "revision": REVISION,
            "license": "Apache-2.0",
        },
        "data": {
            "trajectories": "train.jsonl",
            "card": "card.toml",
            "template": "chatml",
            "max_length": 4096,
        },
        "training": {"epochs": 2, "batch_size": 2, "learning_rate": 0.0002},
    }
    if method == "qlora":
        found["lora"] = {"rank": 8, "alpha": 16, "target_modules": ["q_proj", "v_proj"]}
        found["quantization"] = {"bits": 4}
        found["model_shape"] = dict(SHAPE)
    if method == "distill":
        found["distillation"] = {
            "mode": "logits",
            "temperature": 2.0,
            "alpha": 0.5,
            "teacher_model": {
                "repository": "example-org/example-teacher",
                "revision": TEACHER_REVISION,
                "license": "Apache-2.0",
                "terms": "open-weights-permissive",
            },
        }
    if method == "dpo":
        found["preference"] = {"loss": "sigmoid", "beta": 0.1, "reference": "frozen-copy"}
    for name, change in sections.items():
        if change is None:
            found.pop(name, None)
        elif isinstance(change, dict) and isinstance(found.get(name), dict):
            merged = copy.deepcopy(found[name])
            merged.update(change)
            found[name] = {key: item for key, item in merged.items() if item is not None}
        else:
            found[name] = change
    return found


def preference_documents() -> list[dict[str, Any]]:
    found = []
    for number in range(1, 5):
        task = f"Fix the parser: variant {number} of the failing test."
        for outcome, verdict in (("good", "accept"), ("bad", "reject")):
            found.append(
                document(
                    f"traj-{number}-{outcome}",
                    repository="repo-a" if number <= 2 else "repo-b",
                    incident=f"incident-{number}",
                    task=task,
                    task_id=f"task-{number}",
                    verdict=verdict,
                    regression=False if verdict == "accept" else None,
                    patch_applied=verdict == "accept",
                    answer="The parser now strips each field."
                    if verdict == "accept"
                    else "I could not fix the parser.",
                    created_at=f"2026-12-0{number}T10:00:00Z",
                )
            )
    return found


def write_lines(path: Path, documents: list[dict[str, Any]]) -> Path:
    path.write_text("\n".join(json.dumps(item) for item in documents) + "\n", encoding="utf-8")
    return path


def write_workspace(root: Path, method: str = "sft", *, card: bool = True, **sections: Any) -> Path:
    documents = preference_documents() if method == "dpo" else dataset_documents()
    write_lines(root / "train.jsonl", documents)
    if card:
        text = CARD_FIXTURE.read_text(encoding="utf-8")
        if method == "dpo":
            text = text.replace('purpose = "sft"', 'purpose = "preference"')
        (root / "card.toml").write_text(text, encoding="utf-8")
    path = root / "config.toml"
    path.write_text(toml_text(config_document(method, **sections)) + "\n", encoding="utf-8")
    return path
