import json
import math
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path

from .scores import TeacherError

TEACHER_FILE = "teacher.json"
TEACHER_SCHEMA = 1


@dataclass(frozen=True)
class TeacherFile:
    model: str
    revision: str
    context: int
    features: tuple[str, ...]
    scores: Mapping[int, float]


def write_teacher(path: Path, teacher: TeacherFile) -> None:
    document = {
        "schema": TEACHER_SCHEMA,
        "model": teacher.model,
        "revision": teacher.revision,
        "context": teacher.context,
        "features": list(teacher.features),
        "scores": [[at, score] for at, score in sorted(teacher.scores.items())],
    }
    path.write_text(json.dumps(document) + "\n", encoding="utf-8")


def _number(value: object, name: str, path: Path) -> float:
    if isinstance(value, bool) or not isinstance(value, int | float) or not math.isfinite(value):
        raise TeacherError(f"{path}: {name} must be a finite number")
    return float(value)


def read_teacher(path: Path) -> TeacherFile:
    try:
        document = json.loads(path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as error:
        raise TeacherError(f"{path} is not JSON: {error.msg}") from error
    if not isinstance(document, dict) or document.get("schema") != TEACHER_SCHEMA:
        raise TeacherError(f"{path} is not a teacher file of schema {TEACHER_SCHEMA}")
    features = document.get("features")
    if not isinstance(features, list) or not all(isinstance(item, str) for item in features):
        raise TeacherError(f"{path}: features must be a list of strings")
    rows = document.get("scores")
    if not isinstance(rows, list):
        raise TeacherError(f"{path}: scores must be a list")
    scores: dict[int, float] = {}
    for row in rows:
        if not isinstance(row, list) or len(row) != 2 or not isinstance(row[0], int):  # noqa: PLR2004
            raise TeacherError(f"{path}: every score is a pair of a time and a number")
        score = _number(row[1], "a score", path)
        if score < 0:
            raise TeacherError(f"{path}: a score cannot be negative")
        scores[row[0]] = score
    context = document.get("context")
    if not isinstance(context, int) or context < 2:  # noqa: PLR2004
        raise TeacherError(f"{path}: context must be an integer of at least 2")
    return TeacherFile(
        model=str(document.get("model", "")),
        revision=str(document.get("revision", "")),
        context=context,
        features=tuple(features),
        scores=scores,
    )


def describe(teachers: Sequence[TeacherFile]) -> str:
    kinds = sorted(
        {f"{item.model}@{item.revision[:12]} context {item.context}" for item in teachers}
    )
    return "; ".join(kinds)
