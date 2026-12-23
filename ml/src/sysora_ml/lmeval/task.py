import json
import re
import tomllib
from collections.abc import Mapping
from dataclasses import dataclass
from pathlib import Path

from ..evaluation.timeline import TimelineError, read_timeline
from ..provenance import IDENTIFIER
from ..strict import Problems, Section
from .executor import ExecutorError, check_argv
from .patch import PatchRefusedError, safe_path
from .tree import TreeError, scan_tree

TASK_SCHEMA = 1
KINDS = ("patch", "diagnosis")
EXPECTATIONS = ("diagnosis", "abstain")
TASK_FILES = ("task.toml", "task.json")
WORKSPACE = "workspace"
HIDDEN = "hidden"
PLACEHOLDER = "{test}"
MAXIMUM_TASK_FILE_BYTES = 1_048_576
MAXIMUM_TASKS = 10_000
MAXIMUM_TESTS = 200
MAXIMUM_TIMEOUT_SECONDS = 600.0
DEFAULT_TIMEOUT_SECONDS = 30.0
MAXIMUM_CULPRITS = 50
TEST_ID = re.compile(r"[A-Za-z0-9_][A-Za-z0-9_.:/\[\]=,+\-]{0,199}")
LABEL = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.\-]{0,127}")


class TaskError(ValueError):
    pass


@dataclass(frozen=True)
class Tests:
    command: tuple[str, ...]
    fail_to_pass: tuple[str, ...]
    pass_to_pass: tuple[str, ...]
    timeout_seconds: float

    def argv(self, test: str) -> list[str]:
        return [part.replace(PLACEHOLDER, test) for part in self.command]


@dataclass(frozen=True)
class Truth:
    expect: str
    mechanism: str
    culprits: tuple[str, ...]


@dataclass(frozen=True)
class Task:
    id: str
    kind: str
    description: str
    workspace: Path | None
    hidden: Path | None
    tests: Tests | None
    truth: Truth | None


def _command(table: Section) -> tuple[str, ...]:
    raw = table.raw("command")
    if isinstance(raw, str):
        table.problems.add(
            f"{table.name('command')} must be a list of arguments, never a shell string"
        )
        return ()
    command = table.strings("command", items=64, length=1_024, allow_empty=False)
    try:
        check_argv(command)
    except ExecutorError as error:
        table.problems.add(f"{table.name('command')}: {error}")
        return ()
    if command and not any(PLACEHOLDER in part for part in command[1:]):
        table.problems.add(f"{table.name('command')} must hold {PLACEHOLDER} in an argument")
    if command and PLACEHOLDER in command[0]:
        table.problems.add(f"{table.name('command')} cannot take its program from {PLACEHOLDER}")
    return command


def _test_ids(table: Section, key: str, *, allow_empty: bool) -> tuple[str, ...]:
    found = table.strings(key, items=MAXIMUM_TESTS, length=200, unique=True)
    if not found and not allow_empty:
        table.problems.add(f"{table.name(key)} must not be empty")
    for identifier in found:
        if not TEST_ID.fullmatch(identifier):
            table.problems.add(
                f"{table.name(key)} has the test id {identifier!r}, which is not valid"
            )
    return found


def _tests(table: Section) -> Tests:
    command = _command(table)
    fail_to_pass = _test_ids(table, "fail_to_pass", allow_empty=False)
    pass_to_pass = _test_ids(table, "pass_to_pass", allow_empty=True)
    both = set(fail_to_pass) & set(pass_to_pass)
    if both:
        table.problems.add(f"{table.path} lists a test as both fail_to_pass and pass_to_pass")
    if len(fail_to_pass) + len(pass_to_pass) > MAXIMUM_TESTS:
        table.problems.add(f"{table.path} has more than {MAXIMUM_TESTS} tests")
    timeout = table.optional_number(
        "timeout_seconds", minimum=0.0, maximum=MAXIMUM_TIMEOUT_SECONDS, exclusive=True
    )
    return Tests(command, fail_to_pass, pass_to_pass, timeout or DEFAULT_TIMEOUT_SECONDS)


def _inside(directory: Path, name: str, table: Section, key: str) -> Path | None:
    try:
        safe_path(name)
    except PatchRefusedError as error:
        table.problems.add(f"{table.name(key)}: {error}")
        return None
    path = directory / name
    if not path.is_file() or path.is_symlink():
        table.problems.add(f"{table.name(key)} names {name!r}, which is not a file of the task")
        return None
    return path


def _from_timeline(table: Section, directory: Path) -> tuple[str, tuple[str, ...]]:
    name, fault = table.text("timeline"), table.text("fault")
    path = _inside(directory, name, table, "timeline") if name else None
    if path is None:
        return "", ()
    try:
        faults = {item.id: item for item in read_timeline(path).faults}
    except (TimelineError, OSError, UnicodeDecodeError) as error:
        table.problems.add(f"{table.name('timeline')}: {error}")
        return "", ()
    if fault not in faults:
        table.problems.add(f"{table.name('fault')} names {fault!r}, which the timeline lacks")
        return "", ()
    return faults[fault].mechanism, faults[fault].entities


def _truth(table: Section, directory: Path) -> Truth:
    expect = table.choice("expect", EXPECTATIONS)
    if expect == "abstain":
        return Truth(expect, "", ())
    if table.has("timeline") or table.has("fault"):
        mechanism, culprits = _from_timeline(table, directory)
        if table.has("mechanism") or table.has("culprits"):
            table.problems.add(f"{table.path} takes either a timeline or explicit values, not both")
    else:
        mechanism = table.pattern("mechanism", LABEL, "a plain mechanism class")
        culprits = table.strings("culprits", items=MAXIMUM_CULPRITS, length=512, allow_empty=False)
    if expect and not mechanism:
        table.problems.add(f"{table.path} needs a mechanism class")
    if expect and not culprits:
        table.problems.add(f"{table.path} needs at least one culprit")
    return Truth(expect, mechanism, tuple(sorted(set(culprits))))


def _directory(root: Section, directory: Path, name: str, *, required: bool) -> Path | None:
    path = directory / name
    if not path.is_dir():
        if required:
            root.problems.add(f"the task needs a {name} directory")
        return None
    try:
        scan_tree(path)
    except TreeError as error:
        root.problems.add(f"{name}: {error}")
        return None
    return path


def parse_task(raw: object, directory: Path) -> Task:
    problems = Problems()
    root = Section(raw, "", problems)
    schema = root.integer("schema")
    if root.has("schema") and schema != TASK_SCHEMA:
        problems.add(f"schema is {schema}, this reader supports {TASK_SCHEMA}")
    identifier = root.pattern("id", IDENTIFIER, "a plain name")
    kind = root.choice("kind", KINDS)
    description = root.text("description", limit=2_000)
    tests = truth = workspace = hidden = None
    if kind == "patch":
        tests = _tests(root.table("tests"))
        workspace = _directory(root, directory, WORKSPACE, required=True)
        hidden = _directory(root, directory, HIDDEN, required=False)
    elif kind == "diagnosis":
        truth = _truth(root.table("diagnosis"), directory)
    root.finish()
    problems.raise_if_any(TaskError)
    return Task(identifier, kind, description, workspace, hidden, tests, truth)


def _document(directory: Path) -> Mapping[str, object]:
    found = [directory / name for name in TASK_FILES if (directory / name).is_file()]
    if len(found) != 1:
        raise TaskError(f"{directory} needs exactly one of {' or '.join(TASK_FILES)}")
    path = found[0]
    if path.stat().st_size > MAXIMUM_TASK_FILE_BYTES:
        raise TaskError(f"{path} is larger than {MAXIMUM_TASK_FILE_BYTES} bytes")
    try:
        text = path.read_text(encoding="utf-8")
        loaded = tomllib.loads(text) if path.suffix == ".toml" else json.loads(text)
    except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError, json.JSONDecodeError) as error:
        raise TaskError(f"{path} cannot be read: {error}") from error
    except RecursionError as error:
        raise TaskError(f"{path} nests too deeply") from error
    if not isinstance(loaded, dict):
        raise TaskError(f"{path} must hold one object")
    return loaded


def load_task(directory: Path) -> Task:
    try:
        return parse_task(_document(directory), directory)
    except TaskError as error:
        raise TaskError(f"{directory.name}: {error}") from error


def load_tasks(root: Path) -> dict[str, Task]:
    if not root.is_dir():
        raise TaskError(f"{root} is not a directory")
    directories = sorted(entry for entry in root.iterdir() if entry.is_dir())
    if not directories:
        raise TaskError(f"{root} holds no task directory")
    if len(directories) > MAXIMUM_TASKS:
        raise TaskError(f"{root} holds more than {MAXIMUM_TASKS} tasks")
    tasks: dict[str, Task] = {}
    for directory in directories:
        task = load_task(directory)
        if task.id in tasks:
            raise TaskError(f"the task id {task.id!r} is used twice")
        tasks[task.id] = task
    return tasks
