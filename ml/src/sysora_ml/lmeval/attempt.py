import re
from collections.abc import Iterator
from dataclasses import dataclass
from pathlib import Path

from ..jsonlines import JsonLineError, bounded_lines, strict_loads
from ..provenance import IDENTIFIER
from ..strict import Problems, Section
from .patch import MAXIMUM_PATCH_BYTES
from .task import KINDS, LABEL, MAXIMUM_CULPRITS

ATTEMPT_SCHEMA = 1
MAXIMUM_ATTEMPTS = 100_000
MAXIMUM_LINE_BYTES = 4 * MAXIMUM_PATCH_BYTES
MAXIMUM_SEED = 2**63 - 1
MAXIMUM_TOOL_CALLS = 1_000_000
UNSAFE_ENTITY = re.compile(r"[\x00-\x08\x0b-\x1f]")


class AttemptError(ValueError):
    pass


@dataclass(frozen=True)
class ToolCalls:
    total: int
    valid: int


@dataclass(frozen=True)
class Diagnosis:
    abstain: bool
    mechanism: str
    culprits: tuple[str, ...]


@dataclass(frozen=True)
class Attempt:
    task_id: str
    seed: int
    kind: str
    patch: str | None
    diagnosis: Diagnosis | None
    tool_calls: ToolCalls | None


def _diagnosis(table: Section) -> Diagnosis:
    abstain = table.flag("abstain")
    mechanism = table.optional_pattern("mechanism", LABEL, "a plain mechanism class")
    culprits = table.optional_strings("culprits", items=MAXIMUM_CULPRITS, length=512) or ()
    if abstain and (mechanism or culprits):
        table.problems.add(f"{table.path} cannot abstain and also name a mechanism or culprits")
    if not abstain and not mechanism:
        table.problems.add(f"{table.path} needs a mechanism, or abstain set to true")
    if any(UNSAFE_ENTITY.search(culprit) for culprit in culprits):
        table.problems.add(f"{table.name('culprits')} holds control characters")
    return Diagnosis(abstain, mechanism or "", culprits)


def _tool_calls(table: Section | None) -> ToolCalls | None:
    if table is None:
        return None
    total = table.integer("total", maximum=MAXIMUM_TOOL_CALLS)
    valid = table.integer("valid", maximum=MAXIMUM_TOOL_CALLS)
    if valid > total:
        table.problems.add(f"{table.path}.valid cannot be more than total")
    return ToolCalls(total, valid)


def parse_attempt(raw: object) -> Attempt:
    problems = Problems()
    root = Section(raw, "", problems)
    schema = root.integer("schema")
    if root.has("schema") and schema != ATTEMPT_SCHEMA:
        problems.add(f"schema is {schema}, this reader supports {ATTEMPT_SCHEMA}")
    identifier = root.pattern("task_id", IDENTIFIER, "a plain name")
    seed = root.integer("seed", maximum=MAXIMUM_SEED)
    kind = root.choice("kind", KINDS)
    patch = diagnosis = None
    if kind == "patch":
        patch = root.text("patch", limit=MAXIMUM_PATCH_BYTES, allow_empty=True)
    elif kind == "diagnosis":
        diagnosis = _diagnosis(root.table("diagnosis"))
    calls = _tool_calls(root.optional_table("tool_calls"))
    root.finish()
    problems.raise_if_any(AttemptError)
    return Attempt(identifier, seed, kind, patch, diagnosis, calls)


def _parsed(path: Path) -> Iterator[Attempt]:
    seen: set[tuple[str, int]] = set()
    count = 0
    with path.open("rb") as stream:
        for number, data in bounded_lines(stream, MAXIMUM_LINE_BYTES):
            if data is None:
                raise AttemptError(f"line {number}: is longer than {MAXIMUM_LINE_BYTES} bytes")
            count += 1
            if count > MAXIMUM_ATTEMPTS:
                raise AttemptError(f"{path} has more than {MAXIMUM_ATTEMPTS} attempts")
            try:
                attempt = parse_attempt(strict_loads(data))
            except (JsonLineError, AttemptError) as error:
                raise AttemptError(f"line {number}: {error}") from error
            key = (attempt.task_id, attempt.seed)
            if key in seen:
                raise AttemptError(
                    f"line {number}: repeats the attempt of {attempt.task_id!r} "
                    f"with seed {attempt.seed}"
                )
            seen.add(key)
            yield attempt


def read_attempts(path: Path) -> list[Attempt]:
    try:
        attempts = list(_parsed(path))
    except OSError as error:
        raise AttemptError(f"{path} cannot be read: {error}") from error
    if not attempts:
        raise AttemptError(f"{path} holds no attempt")
    return attempts
