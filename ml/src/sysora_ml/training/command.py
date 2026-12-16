import argparse
import json
import sys
from collections.abc import Sequence
from pathlib import Path

from ..manifest import TIERS
from ..teacher.files import TEACHER_FILE
from .dataset import assign_runs, build_dataset
from .labels import DuringFaults, FutureLevel, LabelRule
from .runs import Run, discover_runs
from .spec import parse_duration, parse_feature

USAGE_ERROR = 2
DEFAULT_WINDOW = 30
NUMPY_MISSING = (
    "training needs numpy: "
    "install it with  uv sync --extra train  in the ml directory of the repository"
)


DOMAINS = ("memory", "cpu", "storage", "network", "kernel", "container", "agent", "other")


class CommandError(ValueError):
    pass


def arguments() -> argparse.ArgumentParser:
    train = argparse.ArgumentParser(add_help=False)
    train.add_argument(
        "--out", type=Path, required=True, help="writes DIR/pack and DIR/report.json"
    )
    train.add_argument(
        "--runs",
        type=Path,
        action="append",
        required=True,
        metavar="DIR",
        help=(
            "a directory whose subdirectories are runs, each with a trace.jsonl "
            "and optionally a timeline.toml; repeatable"
        ),
    )
    train.add_argument("--id", required=True, help="the model id in the manifest")
    train.add_argument(
        "--domain", required=True, choices=DOMAINS, help="the domain of the findings it raises"
    )
    train.add_argument("--tier", choices=TIERS, default="nano")
    train.add_argument("--license", required=True, help="the license you grant on the weights")
    train.add_argument("--pack-name", help="the name of the pack in its manifest (default: --id)")
    train.add_argument(
        "--pack-version", default="0.1.0", help="the version of the pack in its manifest"
    )
    train.add_argument(
        "--feature",
        action="append",
        required=True,
        metavar="SERIES",
        help='an input series, such as mem.used_percent or pressure.some_avg10{resource="memory"}',
    )
    train.add_argument("--window", type=int, default=DEFAULT_WINDOW, help="points of each series")
    train.add_argument("--label", choices=("future-level", "faults"), required=True)
    train.add_argument("--target", help="future-level: the series that is watched")
    train.add_argument("--level", type=float, help="future-level: the level it must reach")
    train.add_argument("--horizon", help="future-level: how far ahead, such as 60s")
    train.add_argument("--below", action="store_true", help="future-level: fall to the level")
    train.add_argument(
        "--include-in-breach",
        action="store_true",
        help="future-level: keep windows that are already past the level",
    )
    train.add_argument(
        "--fault-domain",
        action="append",
        metavar="DOMAIN",
        help="faults: a domain of the timeline whose faults count (the model domain by default)",
    )
    train.add_argument("--validation-run", action="append", default=[], metavar="NAME")
    train.add_argument("--test-run", action="append", default=[], metavar="NAME")
    train.add_argument("--seed", type=int, default=0)
    train.add_argument("--hidden", default="16", help="hidden layer sizes, such as 16 or 32,16")
    train.add_argument("--activation", choices=("relu", "tanh"), default="relu")
    train.add_argument("--learning-rate", type=float, default=1e-3)
    train.add_argument("--weight-decay", type=float, default=1e-4)
    train.add_argument("--batch-size", type=int, default=64)
    train.add_argument("--max-epochs", type=int, default=300)
    train.add_argument("--patience", type=int, default=20)
    train.add_argument("--warning-rate", type=float, default=0.01)
    train.add_argument("--critical-rate", type=float, default=0.001)
    train.add_argument("--warning-floor", type=float, default=0.5)
    train.add_argument("--critical-floor", type=float, default=0.9)
    train.add_argument("--baseline-feature", type=int, default=0)
    train.add_argument(
        "--teacher-weight",
        type=float,
        default=0.0,
        help="share of the loss that follows the teacher file of each run, from 0 to below 1",
    )
    train.add_argument(
        "--teacher-file",
        default=TEACHER_FILE,
        help=f"the teacher file read in each run (default {TEACHER_FILE})",
    )
    return train


def _rule(options: argparse.Namespace) -> LabelRule:
    if options.label == "faults":
        for name in ("target", "level", "horizon"):
            if getattr(options, name) is not None:
                raise CommandError(f"--{name} belongs to --label future-level")
        domains = options.fault_domain or [options.domain]
        return DuringFaults(frozenset(domains))
    if options.fault_domain:
        raise CommandError("--fault-domain belongs to --label faults")
    for name in ("target", "level", "horizon"):
        if getattr(options, name) is None:
            raise CommandError(f"--label future-level needs --{name}")
    return FutureLevel(
        parse_feature(options.target),
        level=options.level,
        horizon_ms=parse_duration(options.horizon),
        above=not options.below,
        exclude_in_breach=not options.include_in_breach,
    )


def _runs(directories: Sequence[Path], teacher_file: str) -> list[Run]:
    if Path(teacher_file).name != teacher_file:
        raise CommandError("--teacher-file takes a file name, not a path")
    runs: list[Run] = []
    for directory in directories:
        runs += discover_runs(directory, teacher_file)
    return runs


def _hidden(text: str) -> tuple[int, ...]:
    try:
        sizes = tuple(int(part) for part in text.split(",") if part.strip())
    except ValueError as error:
        raise CommandError(f"--hidden takes sizes such as 16 or 32,16, not {text!r}") from error
    if not sizes:
        raise CommandError("--hidden needs at least one size")
    return sizes


def run(options: argparse.Namespace) -> int:
    try:
        from .export import ModelIdentity, build_report, render_summary, write_outputs
        from .mlp import MlpConfig
        from .train import TrainConfig, train
    except ModuleNotFoundError as error:
        if error.name != "numpy":
            raise
        sys.stderr.write(f"error: {NUMPY_MISSING}\n")
        return USAGE_ERROR
    try:
        rule = _rule(options)
        features = [parse_feature(text) for text in options.feature]
        dataset = build_dataset(
            _runs(options.runs, options.teacher_file), features, window=options.window, rule=rule
        )
        assignment = assign_runs(
            dataset.runs,
            validation=options.validation_run,
            test=options.test_run,
            seed=options.seed,
        )
        config = TrainConfig(
            mlp=MlpConfig(
                hidden=_hidden(options.hidden),
                activation=options.activation,
                learning_rate=options.learning_rate,
                weight_decay=options.weight_decay,
                batch_size=options.batch_size,
                max_epochs=options.max_epochs,
                patience=options.patience,
                seed=options.seed,
            ),
            warning_rate=options.warning_rate,
            critical_rate=options.critical_rate,
            warning_floor=options.warning_floor,
            critical_floor=options.critical_floor,
            baseline_feature=options.baseline_feature,
            teacher_weight=options.teacher_weight,
        )
        if not 0.0 <= options.teacher_weight < 1.0:
            raise CommandError("--teacher-weight must be at least 0 and below 1")
        trained = train(dataset, assignment, config)
        identity = ModelIdentity(
            id=options.id,
            domain=options.domain,
            tier=options.tier,
            license=options.license,
            pack_name=options.pack_name,
            pack_version=options.pack_version,
        )
        report = build_report(trained, dataset, assignment, rule, identity, config)
        write_outputs(options.out, trained, dataset, report, identity, config)
    except (ValueError, OSError) as error:
        sys.stderr.write(f"error: {error}\n")
        return USAGE_ERROR
    sys.stdout.write(render_summary(json.loads(json.dumps(report))))
    sys.stdout.write(f"wrote {options.out / 'pack'} and {options.out / 'report.json'}\n")
    return 0
