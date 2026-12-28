import argparse
import sys
from pathlib import Path

from ..evaluation.alerts import AlertError
from ..evaluation.metrics import DEFAULT_RESAMPLES, EvaluationError
from ..evaluation.operating import DEFAULT_TARGETS
from ..evaluation.protocol import DEFAULT_FAMILY, DEFAULT_PERMUTATIONS, read_family
from ..evaluation.timeline import TimelineError
from ..evaluation.trace import TraceError
from .analysis import analyze
from .errors import BenchError
from .options import Options
from .render import render_json, render_markdown
from .replay import DEFAULT_TIMEOUT

USAGE_ERROR = 2
REPORT = "report.md"
DOCUMENT = "report.json"


def arguments() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(add_help=False)
    parser.add_argument(
        "runs",
        type=Path,
        metavar="RUNS_DIR",
        help="the directory of runs of a campaign; every run holds run.toml and trace.jsonl",
    )
    parser.add_argument(
        "--out", type=Path, required=True, help="writes DIR/report.md and report.json"
    )
    parser.add_argument(
        "--sysora",
        type=Path,
        metavar="BINARY",
        help="the agent binary, to replay the perturbed traces for B0 in the robustness table",
    )
    parser.add_argument("--overhead", type=Path, metavar="FILE", help="the overhead.json of E1")
    parser.add_argument(
        "--support",
        type=Path,
        metavar="FILE",
        help="the support.json of the campaign (default: RUNS_DIR/support.json when it exists)",
    )
    parser.add_argument("--seed", type=int, default=0, help="seed of every resampling")
    parser.add_argument(
        "--resamples", type=int, default=DEFAULT_RESAMPLES, help="bootstrap resamples per interval"
    )
    parser.add_argument(
        "--permutations",
        type=int,
        default=DEFAULT_PERMUTATIONS,
        help="sign-flip permutations beyond 14 runs, where the test is seeded Monte Carlo",
    )
    parser.add_argument(
        "--robustness",
        action="store_true",
        help="add the robustness table (runs the baselines again)",
    )
    parser.add_argument(
        "--family",
        type=Path,
        metavar="FILE",
        help="the family of comparisons to correct together, declared before the evaluation",
    )
    parser.add_argument(
        "--recall",
        type=float,
        action="append",
        dest="recalls",
        metavar="SHARE",
        help=f"a recall at which to count false alarms, repeatable (default: {DEFAULT_TARGETS})",
    )
    parser.add_argument(
        "--exclude-unreliable",
        action="store_true",
        help="leave out the runs recorded on a host marked unreliable (default: flag them)",
    )
    parser.add_argument(
        "--timing",
        action="store_true",
        help="measure the seconds each baseline takes; the report is then not reproducible",
    )
    parser.add_argument(
        "--timeout",
        type=float,
        default=DEFAULT_TIMEOUT,
        help="seconds to wait for one replay of the agent binary",
    )
    return parser


def _options(arguments: argparse.Namespace) -> Options:
    recalls = tuple(arguments.recalls) if arguments.recalls else DEFAULT_TARGETS
    if any(not 0 < value <= 1 for value in recalls):
        raise EvaluationError("a recall is a share above 0 and at most 1")
    if arguments.resamples < 1 or arguments.permutations < 1 or arguments.timeout <= 0:
        raise EvaluationError("the resamples, the permutations and the timeout must be positive")
    family = read_family(arguments.family) if arguments.family else DEFAULT_FAMILY
    return Options(
        seed=arguments.seed,
        resamples=arguments.resamples,
        permutations=arguments.permutations,
        exclude_unreliable=arguments.exclude_unreliable,
        robustness=arguments.robustness,
        timing=arguments.timing,
        sysora=arguments.sysora,
        overhead=arguments.overhead,
        support=arguments.support,
        timeout=arguments.timeout,
        recalls=recalls,
        family=family,
    )


def run(arguments: argparse.Namespace) -> int:
    try:
        options = _options(arguments)
        document = analyze(arguments.runs, options)
        arguments.out.mkdir(parents=True, exist_ok=True)
        (arguments.out / REPORT).write_text(render_markdown(document), encoding="utf-8")
        (arguments.out / DOCUMENT).write_text(render_json(document), encoding="utf-8")
    except (BenchError, EvaluationError, TraceError, TimelineError, AlertError, OSError) as error:
        sys.stderr.write(f"error: {error}\n")
        return USAGE_ERROR
    family = document["comparisons"]["family"]
    sys.stdout.write(
        f"wrote {arguments.out / REPORT} and {arguments.out / DOCUMENT}\n"
        f"family {family['name']} sha256:{family['digest']}\n"
    )
    return 0
