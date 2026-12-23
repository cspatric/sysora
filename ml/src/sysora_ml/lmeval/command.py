import argparse
import sys
from collections.abc import Sequence
from pathlib import Path

from ..evaluation.metrics import DEFAULT_LEVEL, DEFAULT_RESAMPLES
from .attempt import AttemptError, read_attempts
from .diagnosis import DEFAULT_RANKS, DiagnosisError
from .executor import DEFAULT_MAX_OUTPUT_BYTES, DEFAULT_PATH, ExecutorError, LocalExecutor
from .report import ArmReport, compare, render_json, render_text, summarize
from .runner import InputError, Result, check_task, run_attempts
from .task import Task, TaskError, load_tasks
from .tree import TreeError

USAGE_ERROR = 2
PROBLEMS = 1
MAXIMUM_RESAMPLES = 100_000


def register(parser: argparse.ArgumentParser) -> None:
    parser.add_argument("--tasks", type=Path, required=True, metavar="DIR")
    parser.add_argument("--attempts", type=Path, required=True, metavar="FILE")
    parser.add_argument("--baseline-attempts", type=Path, metavar="FILE")
    parser.add_argument("--format", choices=("text", "json"), default="text")
    parser.add_argument("--seed", type=int, default=0)
    parser.add_argument("--resamples", type=int, default=DEFAULT_RESAMPLES)
    parser.add_argument("--rank", type=int, action="append", dest="ranks", metavar="K")
    parser.add_argument("--allow-partial", action="store_true")
    parser.add_argument(
        "--check-tasks",
        action="store_true",
        help="first run the tests on the base workspace of every patch task",
    )
    parser.add_argument("--path", default=DEFAULT_PATH, help="PATH of the test commands")
    parser.add_argument("--max-output-bytes", type=int, default=DEFAULT_MAX_OUTPUT_BYTES)


def _check_tasks(tasks: dict[str, Task], executor: LocalExecutor) -> list[str]:
    problems: list[str] = []
    for task in tasks.values():
        if task.kind == "patch":
            problems.extend(check_task(task, executor))
    return problems


def _arm(
    name: str,
    path: Path,
    tasks: dict[str, Task],
    executor: LocalExecutor,
    options: argparse.Namespace,
    ranks: tuple[int, ...],
) -> tuple[ArmReport, list[Result]]:
    results, missing = run_attempts(
        tasks,
        read_attempts(path),
        executor,
        ranks=ranks,
        allow_partial=options.allow_partial,
    )
    report = summarize(
        name,
        results,
        len({result.task_id for result in results}),
        missing,
        level=DEFAULT_LEVEL,
        resamples=options.resamples,
        seed=options.seed,
    )
    return report, results


def _evaluate(options: argparse.Namespace) -> int:
    if not 1 <= options.resamples <= MAXIMUM_RESAMPLES:
        raise InputError(f"--resamples must be from 1 to {MAXIMUM_RESAMPLES}")
    ranks: tuple[int, ...] = tuple(options.ranks) if options.ranks else DEFAULT_RANKS
    tasks = load_tasks(options.tasks)
    executor = LocalExecutor(path=options.path, max_output_bytes=options.max_output_bytes)
    if options.check_tasks:
        problems = _check_tasks(tasks, executor)
        for problem in problems:
            sys.stdout.write(f"{problem}\n")
        if problems:
            return PROBLEMS
    first, first_results = _arm(
        options.attempts.stem, options.attempts, tasks, executor, options, ranks
    )
    arms: Sequence[ArmReport] = [first]
    comparison = None
    if options.baseline_attempts is not None:
        stem = options.baseline_attempts.stem
        name = stem if stem != options.attempts.stem else f"{stem}-baseline"
        second, second_results = _arm(
            name, options.baseline_attempts, tasks, executor, options, ranks
        )
        arms = [first, second]
        comparison = compare(
            (first.name, first_results),
            (second.name, second_results),
            resamples=options.resamples,
            level=DEFAULT_LEVEL,
            seed=options.seed,
        )
    render = render_json if options.format == "json" else render_text
    sys.stdout.write(render(arms, comparison))
    return 0


def run(options: argparse.Namespace) -> int:
    try:
        return _evaluate(options)
    except (
        TaskError,
        AttemptError,
        InputError,
        DiagnosisError,
        ExecutorError,
        TreeError,
        ValueError,
        OSError,
    ) as error:
        sys.stderr.write(f"error: {error}\n")
        return USAGE_ERROR
