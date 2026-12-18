import tempfile
from collections.abc import Sequence
from dataclasses import dataclass
from pathlib import Path

from .attempt import Attempt, ToolCalls
from .diagnosis import DEFAULT_RANKS, DiagnosisScore, score_diagnosis
from .executor import ExecutionResult, Executor
from .patch import PatchRefusedError, inspect_patch
from .task import Task, Tests
from .tree import TreeError, copy_tree, scan_tree

RESOLVED = "resolved"
PATCH_NOT_APPLIED = "patch_not_applied"
TESTS_FAILED = "tests_failed"
REGRESSION = "regression"
TIMEOUT = "timeout"
UNVERIFIED = "unverified"
OUTCOMES = (RESOLVED, PATCH_NOT_APPLIED, TESTS_FAILED, REGRESSION, TIMEOUT, UNVERIFIED)
GROUP_FIX = "fail_to_pass"
GROUP_KEEP = "pass_to_pass"
PASSED = "passed"
FAILED = "failed"
TIMED_OUT = "timeout"
UNRUNNABLE = "unrunnable"
APPLY_TIMEOUT_SECONDS = 30.0
SHOWN_OUTPUT = 300
GIT_APPLY = ("git", "apply", "--whitespace=nowarn")


class InputError(ValueError):
    pass


@dataclass(frozen=True)
class ExecutedTest:
    test: str
    group: str
    status: str
    seconds: float


@dataclass(frozen=True)
class PatchOutcome:
    outcome: str
    reason: str
    runs: tuple[ExecutedTest, ...]


@dataclass(frozen=True)
class Result:
    task_id: str
    seed: int
    kind: str
    outcome: str | None
    reason: str
    diagnosis: DiagnosisScore | None
    tool_calls: ToolCalls | None


def _status(result: ExecutionResult) -> str:
    if not result.started:
        return UNRUNNABLE
    if result.timed_out:
        return TIMED_OUT
    return PASSED if result.exit_code == 0 else FAILED


def _first_line(text: str) -> str:
    lines = [line.strip() for line in text.splitlines() if line.strip()]
    return (lines[0] if lines else "no output")[:SHOWN_OUTPUT]


def _execute(
    tests: Tests, executor: Executor, work: Path, groups: Sequence[tuple[str, Sequence[str]]]
) -> tuple[ExecutedTest, ...]:
    runs: list[ExecutedTest] = []
    for group, names in groups:
        for name in names:
            result = executor.run(tests.argv(name), cwd=work, timeout_seconds=tests.timeout_seconds)
            status = _status(result)
            runs.append(ExecutedTest(name, group, status, result.seconds))
            if status in {UNRUNNABLE, TIMED_OUT}:
                return tuple(runs)
    return tuple(runs)


def decide(runs: Sequence[ExecutedTest]) -> tuple[str, str]:
    for status, outcome, what in (
        (UNRUNNABLE, UNVERIFIED, "could not be started"),
        (TIMED_OUT, TIMEOUT, "ran out of time"),
    ):
        stuck = [run for run in runs if run.status == status]
        if stuck:
            return outcome, f"the test {stuck[0].test!r} {what}"
    broken = [run for run in runs if run.group == GROUP_KEEP and run.status == FAILED]
    if broken:
        return REGRESSION, f"the pass-to-pass test {broken[0].test!r} failed"
    missed = [run for run in runs if run.group == GROUP_FIX and run.status == FAILED]
    if missed:
        return TESTS_FAILED, f"the fail-to-pass test {missed[0].test!r} still fails"
    return RESOLVED, "every fail-to-pass test passes and no pass-to-pass test fails"


def _apply(executor: Executor, work: Path, patch_file: Path) -> PatchOutcome | None:
    for step in (("--check",), ()):
        argv = [*GIT_APPLY, *step, "--", str(patch_file)]
        result = executor.run(argv, cwd=work, timeout_seconds=APPLY_TIMEOUT_SECONDS)
        if not result.started:
            return PatchOutcome(UNVERIFIED, f"git could not be started: {result.launch_error}", ())
        if result.timed_out:
            return PatchOutcome(UNVERIFIED, "git ran out of time applying the patch", ())
        if result.exit_code != 0:
            return PatchOutcome(PATCH_NOT_APPLIED, _first_line(result.output), ())
    return None


def protected_paths(task: Task) -> frozenset[str]:
    if task.hidden is None:
        return frozenset()
    try:
        return frozenset(scan_tree(task.hidden))
    except TreeError as error:
        raise InputError(str(error)) from error


def _require_patch_task(task: Task) -> tuple[Tests, Path]:
    if task.tests is None or task.workspace is None:
        raise InputError(f"{task.id} is not a patch task")
    return task.tests, task.workspace


def evaluate_patch(task: Task, patch: str, executor: Executor) -> PatchOutcome:
    tests, workspace = _require_patch_task(task)
    try:
        inspect_patch(patch, protected_paths(task))
    except PatchRefusedError as error:
        return PatchOutcome(PATCH_NOT_APPLIED, f"refused before anything ran: {error}", ())
    with tempfile.TemporaryDirectory(
        prefix="sysora-lmeval-", ignore_cleanup_errors=True
    ) as scratch:
        work = Path(scratch) / "work"
        copy_tree(workspace, work)
        patch_file = Path(scratch) / "patch.diff"
        patch_file.write_text(patch, encoding="utf-8")
        failure = _apply(executor, work, patch_file)
        if failure is not None:
            return failure
        if task.hidden is not None:
            copy_tree(task.hidden, work)
        runs = _execute(
            tests,
            executor,
            work,
            ((GROUP_FIX, tests.fail_to_pass), (GROUP_KEEP, tests.pass_to_pass)),
        )
    outcome, reason = decide(runs)
    return PatchOutcome(outcome, reason, runs)


def check_task(task: Task, executor: Executor) -> list[str]:
    tests, workspace = _require_patch_task(task)
    with tempfile.TemporaryDirectory(
        prefix="sysora-lmeval-", ignore_cleanup_errors=True
    ) as scratch:
        work = Path(scratch) / "work"
        copy_tree(workspace, work)
        if task.hidden is not None:
            copy_tree(task.hidden, work)
        runs = _execute(
            tests,
            executor,
            work,
            ((GROUP_FIX, tests.fail_to_pass), (GROUP_KEEP, tests.pass_to_pass)),
        )
    problems: list[str] = []
    for run in runs:
        if run.status in {UNRUNNABLE, TIMED_OUT}:
            problems.append(f"{task.id}: the test {run.test!r} {run.status} on the base workspace")
        elif run.group == GROUP_FIX and run.status == PASSED:
            problems.append(
                f"{task.id}: the fail-to-pass test {run.test!r} passes before any patch"
            )
        elif run.group == GROUP_KEEP and run.status == FAILED:
            problems.append(f"{task.id}: the pass-to-pass test {run.test!r} fails before any patch")
    return problems


def check_coverage(
    tasks: dict[str, Task], attempts: Sequence[Attempt], *, allow_partial: bool
) -> int:
    for attempt in attempts:
        task = tasks.get(attempt.task_id)
        if task is None:
            raise InputError(f"the attempt of {attempt.task_id!r} names a task that does not exist")
        if task.kind != attempt.kind:
            raise InputError(
                f"the attempt of {attempt.task_id!r} is a {attempt.kind} attempt "
                f"for a {task.kind} task"
            )
    present = {(attempt.task_id, attempt.seed) for attempt in attempts}
    wanted = {(identifier, seed) for identifier in tasks for seed in {a.seed for a in attempts}}
    missing = sorted(wanted - present)
    if missing and not allow_partial:
        shown = ", ".join(f"{task} seed {seed}" for task, seed in missing[:5])
        raise InputError(
            f"{len(missing)} attempts are missing, for example {shown}; "
            "pass allow_partial to score only what is there"
        )
    return len(missing)


def run_attempts(
    tasks: dict[str, Task],
    attempts: Sequence[Attempt],
    executor: Executor,
    *,
    ranks: tuple[int, ...] = DEFAULT_RANKS,
    allow_partial: bool = False,
) -> tuple[list[Result], int]:
    missing = check_coverage(tasks, attempts, allow_partial=allow_partial)
    results: list[Result] = []
    for attempt in sorted(attempts, key=lambda item: (item.task_id, item.seed)):
        task = tasks[attempt.task_id]
        if attempt.patch is not None:
            done = evaluate_patch(task, attempt.patch, executor)
            results.append(
                Result(
                    task.id,
                    attempt.seed,
                    task.kind,
                    done.outcome,
                    done.reason,
                    None,
                    attempt.tool_calls,
                )
            )
        else:
            score = score_diagnosis(task, attempt, ranks)
            results.append(
                Result(task.id, attempt.seed, task.kind, None, "", score, attempt.tool_calls)
            )
    return results, missing
