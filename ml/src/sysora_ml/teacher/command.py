import argparse
import sys
from collections.abc import Callable, Sequence
from pathlib import Path

from ..evaluation.trace import TraceError, load_trace
from ..training.runs import TRACE_FILE
from ..training.spec import parse_feature
from .chronos import DEFAULT_MODEL, DEFAULT_REVISION, ChronosForecaster
from .files import TEACHER_FILE, TeacherFile, write_teacher
from .scores import Forecaster, TeacherError, score_ticks

USAGE_ERROR = 2
DEFAULT_CONTEXT = 64


def arguments() -> argparse.ArgumentParser:
    teach = argparse.ArgumentParser(add_help=False)
    teach.add_argument(
        "--runs",
        type=Path,
        action="append",
        required=True,
        metavar="DIR",
        help="a directory whose subdirectories are runs with a trace.jsonl; repeatable",
    )
    teach.add_argument(
        "--feature",
        action="append",
        required=True,
        help="a series the teacher forecasts, as for train; repeatable",
    )
    teach.add_argument("--context", type=int, default=DEFAULT_CONTEXT)
    teach.add_argument("--model", default=DEFAULT_MODEL)
    teach.add_argument("--revision", default=DEFAULT_REVISION)
    teach.add_argument(
        "--name",
        default=TEACHER_FILE,
        help=f"the file written in each run (default {TEACHER_FILE})",
    )
    return teach


def _run_directories(roots: Sequence[Path]) -> list[Path]:
    found: list[Path] = []
    for root in roots:
        if not root.is_dir():
            raise TeacherError(f"{root} is not a directory")
        found += [entry for entry in sorted(root.iterdir()) if (entry / TRACE_FILE).is_file()]
    if not found:
        raise TeacherError(f"no run with a {TRACE_FILE} under {', '.join(map(str, roots))}")
    return found


def teach(
    options: argparse.Namespace,
    forecaster_factory: Callable[[str, str], Forecaster] = ChronosForecaster,
) -> int:
    try:
        features = [parse_feature(text) for text in options.feature]
        directories = _run_directories(options.runs)
        if options.context < 2:  # noqa: PLR2004
            raise TeacherError("--context must be at least 2")
        forecaster = forecaster_factory(options.model, options.revision)
        for directory in directories:
            trace = load_trace(directory / TRACE_FILE)
            scores = score_ticks(
                trace.ticks,
                features,
                forecaster,
                context=options.context,
                interval_ms=trace.header.interval_ms,
            )
            write_teacher(
                directory / options.name,
                TeacherFile(
                    model=options.model,
                    revision=options.revision,
                    context=options.context,
                    features=tuple(key.render() for key in features),
                    scores=scores,
                ),
            )
            sys.stdout.write(f"{directory.name}: {len(scores)} scored rounds\n")
    except (TeacherError, TraceError, ValueError, OSError) as error:
        sys.stderr.write(f"error: {error}\n")
        return USAGE_ERROR
    return 0
