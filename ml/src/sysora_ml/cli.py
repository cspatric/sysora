import argparse
import sys
from collections.abc import Sequence
from pathlib import Path

from . import fixture
from .evaluation import (
    AlertError,
    EvaluationError,
    RunFiles,
    TimelineError,
    TraceError,
    build_report,
    compare_reports,
    comparison_json,
    evaluate_run,
    render_comparison,
    render_text,
    to_json,
)
from .evaluation.report import BASELINES
from .pack import verify
from .training import command as training

USAGE_ERROR = 2
RUN_FILES_WITH_ALERTS = 3
RUN_FILES_WITHOUT_ALERTS = 2


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="sysora-ml", description="Sysora model pack tooling")
    commands = parser.add_subparsers(dest="command", required=True)
    contract = commands.add_parser("fixture", help="write the pack used to test the Rust loader")
    contract.add_argument("--out", type=Path, required=True)
    check = commands.add_parser("verify", help="verify the digests of a pack")
    check.add_argument("pack", type=Path)
    evaluate = commands.add_parser(
        "evaluate", help="score the alerts of a detector against a fault timeline"
    )
    evaluate.add_argument(
        "--run",
        nargs="+",
        action="append",
        type=Path,
        required=True,
        metavar="FILE",
        help="TRACE TIMELINE [ALERTS]; repeat for every run",
    )
    evaluate.add_argument("--baseline", choices=sorted(BASELINES))
    evaluate.add_argument("--format", choices=("text", "json"), default="text")
    evaluate.add_argument("--seed", type=int, default=0)
    compare = commands.add_parser(
        "compare", help="compare the alerts of a run with a baseline on the same runs"
    )
    compare.add_argument(
        "--run",
        nargs=3,
        action="append",
        type=Path,
        required=True,
        metavar=("TRACE", "TIMELINE", "ALERTS"),
        help="repeat for every run",
    )
    compare.add_argument("--baseline", choices=sorted(BASELINES), default="b1")
    compare.add_argument("--format", choices=("text", "json"), default="text")
    compare.add_argument("--seed", type=int, default=0)
    commands.add_parser(
        "train",
        parents=[training.arguments()],
        help="train a small model on recorded runs and write it as a model pack",
    )
    return parser


def _runs(options: argparse.Namespace) -> list[RunFiles]:
    expected = RUN_FILES_WITHOUT_ALERTS if options.baseline else RUN_FILES_WITH_ALERTS
    runs: list[RunFiles] = []
    for files in options.run:
        if len(files) != expected:
            what = "TRACE TIMELINE" if options.baseline else "TRACE TIMELINE ALERTS"
            raise EvaluationError(f"--run takes {what} here, and got {len(files)} files")
        alerts = None if options.baseline else files[2]
        runs.append(RunFiles(trace=files[0], timeline=files[1], alerts=alerts))
    return runs


def _evaluate(options: argparse.Namespace) -> int:
    scores = []
    truncated = []
    try:
        for files in _runs(options):
            score, torn = evaluate_run(files, options.baseline)
            scores.append(score)
            if torn:
                truncated.append(str(files.trace))
    except (EvaluationError, TraceError, AlertError, TimelineError, OSError) as error:
        sys.stderr.write(f"error: {error}\n")
        return USAGE_ERROR
    detector = BASELINES[options.baseline] if options.baseline else "alerts"
    report = build_report(detector, scores, truncated, seed=options.seed)
    text = to_json(report) + "\n" if options.format == "json" else render_text(report)
    sys.stdout.write(text)
    return 0


def _compare(options: argparse.Namespace) -> int:
    given = []
    baseline = []
    truncated = []
    try:
        for trace, timeline, alerts in options.run:
            score, torn = evaluate_run(RunFiles(trace, timeline, alerts), None)
            given.append(score)
            baseline.append(evaluate_run(RunFiles(trace, timeline), options.baseline)[0])
            if torn:
                truncated.append(str(trace))
        first = build_report("alerts", given, truncated, seed=options.seed)
        second = build_report(BASELINES[options.baseline], baseline, truncated, seed=options.seed)
        comparison = compare_reports(first, second, seed=options.seed)
    except (EvaluationError, TraceError, AlertError, TimelineError, OSError) as error:
        sys.stderr.write(f"error: {error}\n")
        return USAGE_ERROR
    text = (
        comparison_json(comparison) + "\n"
        if options.format == "json"
        else render_comparison(comparison)
    )
    sys.stdout.write(text)
    return 0


def main(arguments: Sequence[str] | None = None) -> int:
    options = _parser().parse_args(arguments)
    if options.command == "fixture":
        fixture.write(options.out)
        sys.stdout.write(f"wrote {options.out}\n")
        return 0
    if options.command == "evaluate":
        return _evaluate(options)
    if options.command == "compare":
        return _compare(options)
    if options.command == "train":
        return training.run(options)
    problems = verify(options.pack)
    for problem in problems:
        sys.stdout.write(f"rejected {problem.model or '-'}: {problem.message}\n")
    if not problems:
        sys.stdout.write("every model verified\n")
    return 1 if problems else 0
