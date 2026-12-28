import argparse
import sys
from collections.abc import Sequence
from pathlib import Path

from . import fixture
from .architectures import command as architectures
from .bench import command as bench
from .cards import command as cards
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
from .evaluation.detectors import BASELINES
from .features import command as features
from .lm import command as lm
from .pack import verify
from .teacher import command as teacher
from .training import command as training
from .trajectories import command as trajectories

USAGE_ERROR = 2
DEFAULT_BASELINE = "b1"
SECOND_ALERTS = "second alerts"
RUN_FILES_WITH_ALERTS = 3
RUN_FILES_WITHOUT_ALERTS = 2
EXTENSIONS = {
    "card": cards.run,
    "trajectories": trajectories.run,
    "lm": lm.run,
    "features": features.run,
    "architectures": architectures.run,
}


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
        "compare",
        help="compare the alerts of a run with a baseline, or with other alerts, on the same runs",
    )
    compare.add_argument(
        "--run",
        nargs="+",
        action="append",
        type=Path,
        required=True,
        metavar="FILE",
        help=(
            "TRACE TIMELINE ALERTS [SECOND_ALERTS]; repeat for every run. "
            "With SECOND_ALERTS the second detector is those alerts and not a baseline"
        ),
    )
    compare.add_argument("--baseline", choices=sorted(BASELINES))
    compare.add_argument(
        "--shadow",
        action="store_true",
        help=(
            "judge the shadow models of the records: the second detector is the same alerts "
            "with the findings of the shadow models counted as if they had been promoted"
        ),
    )
    compare.add_argument("--format", choices=("text", "json"), default="text")
    compare.add_argument("--seed", type=int, default=0)
    commands.add_parser(
        "report",
        parents=[bench.arguments()],
        help="report a directory of Lab runs: baselines, comparisons, cost and robustness",
    )
    commands.add_parser(
        "teach",
        parents=[teacher.arguments()],
        help="score every round of recorded runs with a forecasting model, for distillation",
    )
    commands.add_parser(
        "train",
        parents=[training.arguments()],
        help="train a small model on recorded runs and write it as a model pack",
    )
    cards.register(commands.add_parser("card", help="validate and render dataset cards"))
    architectures.register(
        commands.add_parser("architectures", help="reference networks for the Rust runtime")
    )
    features.register(commands.add_parser("features", help="the versioned feature specification"))
    trajectories.register(
        commands.add_parser(
            "trajectories", help="validate, redact, gate and split agent trajectories"
        )
    )
    lm.register(commands.add_parser("lm", help="train, evaluate and export a language model"))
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


def _second_detector(options: argparse.Namespace) -> str | None:
    sizes = {len(files) for files in options.run}
    if not sizes <= {3, 4}:
        raise EvaluationError("--run takes TRACE TIMELINE ALERTS [SECOND_ALERTS]")
    if len(sizes) > 1:
        raise EvaluationError("every --run must give second alerts, or none must")
    if options.shadow:
        if sizes != {3} or options.baseline:
            raise EvaluationError("--shadow takes TRACE TIMELINE ALERTS and no baseline")
        return None
    if sizes == {3}:
        return options.baseline or DEFAULT_BASELINE
    if options.baseline:
        raise EvaluationError("--baseline does not apply when every run gives second alerts")
    return None


def _compare(options: argparse.Namespace) -> int:
    given = []
    other = []
    truncated = []
    try:
        baseline = _second_detector(options)
        for trace, timeline, alerts, *rest in options.run:
            score, torn = evaluate_run(RunFiles(trace, timeline, alerts), None)
            given.append(score)
            promoted = rest[0] if rest else (alerts if options.shadow else None)
            second_files = RunFiles(trace, timeline, promoted, include_shadow=options.shadow)
            other.append(evaluate_run(second_files, baseline)[0])
            if torn:
                truncated.append(str(trace))
        name = BASELINES[baseline] if baseline else SECOND_ALERTS
        if options.shadow:
            name = "alerts with shadow models promoted"
        first = build_report("alerts", given, truncated, seed=options.seed)
        second = build_report(name, other, truncated, seed=options.seed)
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
    if options.command == "report":
        return bench.run(options)
    if options.command == "train":
        return training.run(options)
    if options.command == "teach":
        return teacher.teach(options)
    if options.command in EXTENSIONS:
        return EXTENSIONS[options.command](options)
    problems = verify(options.pack)
    for problem in problems:
        sys.stdout.write(f"rejected {problem.model or '-'}: {problem.message}\n")
    if not problems:
        sys.stdout.write("every model verified\n")
    return 1 if problems else 0
