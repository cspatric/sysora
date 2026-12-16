import argparse
import hashlib
import json
import shutil
import statistics
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from .evaluation.timeline import TimelineError, read_timeline

USAGE_ERROR = 2
TRACE_FILE = "trace.jsonl"
TIMELINE_FILE = "timeline.toml"
USED = "mem.used_percent"
AVAILABLE = "mem.available_bytes"
TOTAL = "mem.total_bytes"
MEMORY = "memory"
BASELINE_ROUNDS = 30
EDGE_ROUNDS = 20
DRAW_STEPS = 10_000
FULL = 100.0

Line = dict[str, Any]


class AugmentError(ValueError):
    pass


@dataclass(frozen=True)
class Rise:
    size: float
    ramp: int


@dataclass(frozen=True)
class Plan:
    copies: int = 3
    scales: tuple[float, ...] = (1.0, 0.5, 0.25)
    benign_copies: int = 2
    sizes: tuple[float, ...] = (5.0, 12.0)
    ramps: tuple[int, ...] = (1, 6)
    ceiling: float = 98.0

    def validate(self) -> None:
        if self.copies < 1:
            raise AugmentError("--copies must be at least 1")
        if self.benign_copies < 0:
            raise AugmentError("--benign-copies must not be negative")
        if not self.scales or any(scale <= 0 for scale in self.scales):
            raise AugmentError("every --scale must be above 0")
        if any(size <= 0 for size in self.sizes):
            raise AugmentError("every --rise must be above 0")
        if any(ramp < 1 for ramp in self.ramps):
            raise AugmentError("every --ramp must be at least 1 round")
        if not 0 < self.ceiling <= FULL:
            raise AugmentError("--ceiling must be above 0 and at most 100")


@dataclass(frozen=True)
class Outcome:
    written: int
    skipped: int


def draw(name: str) -> int:
    return int(hashlib.sha256(name.encode()).hexdigest(), 16)


def _named(name: str, part: str) -> str:
    head, dash, tail = name.rpartition("-")
    return f"{head}-{part}-{tail}" if dash else f"{name}-{part}"


def variant_name(name: str, index: int, scale: float) -> str:
    return _named(name, f"aug-v{index}-a{str(scale).replace('.', '')}")


def benign_name(name: str, index: int, size: float, ramp: int) -> str:
    return _named(name, f"ben-v{index}-s{size:g}-r{ramp}")


def read_lines(path: Path) -> list[Line]:
    lines: list[Line] = []
    for number, text in enumerate(path.read_text(encoding="utf-8").splitlines(), start=1):
        if not text.strip():
            continue
        try:
            line = json.loads(text)
        except json.JSONDecodeError as error:
            raise AugmentError(f"{path}:{number} is not valid JSON: {error}") from error
        if not isinstance(line, dict):
            raise AugmentError(f"{path}:{number} is not an object")
        lines.append(line)
    if not lines or lines[0].get("trace") != "header":
        raise AugmentError(f"{path} does not start with a trace header")
    return lines


def _series_id(lines: list[Line], metric: str) -> int | None:
    found = None
    for line in lines:
        series = line.get("trace") == "series" and line.get("metric") == metric
        if series and not line.get("labels"):
            found = int(line["id"])
    return found


def _value(tick: Line, identifier: int) -> float | None:
    for entry in tick["values"]:
        if entry[0] == identifier:
            return float(entry[1])
    return None


def _shifted(
    used: list[float | None], name: str, scale: float, rise: Rise | None, ceiling: float
) -> list[float | None] | None:
    known = [value for value in used[:BASELINE_ROUNDS] if value is not None]
    if not known:
        raise AugmentError(f"{USED} has no value in the first {BASELINE_ROUNDS} rounds")
    base = statistics.median(known)
    seed = draw(name)
    shifted = [None if value is None else base + scale * (value - base) for value in used]
    if rise is not None:
        span = len(shifted) - 2 * EDGE_ROUNDS
        if span < 1:
            raise AugmentError(f"a benign rise needs more than {2 * EDGE_ROUNDS} rounds")
        start = EDGE_ROUNDS + seed % span
        shifted = [
            None
            if value is None
            else value + rise.size * min(max(index - start + 1, 0), rise.ramp) / rise.ramp
            for index, value in enumerate(shifted)
        ]
    room = ceiling - max(value for value in shifted if value is not None)
    if room < 0:
        return None
    offset = room * ((seed >> 64) % DRAW_STEPS) / DRAW_STEPS
    return [None if value is None else value + offset for value in shifted]


def _rewrite(
    lines: list[Line],
    shifted: list[float | None],
    used_id: int,
    available_id: int | None,
    total_id: int | None,
) -> list[Line]:
    rewritten: list[Line] = []
    total = None
    position = 0
    for line in lines:
        if line.get("trace") != "tick":
            rewritten.append(line)
            continue
        value = shifted[position]
        position += 1
        values = [[entry[0], entry[1]] for entry in line["values"]]
        for identifier, raw in values:
            if identifier == total_id:
                total = raw
        if value is not None:
            for pair in values:
                if pair[0] == used_id:
                    pair[1] = value
                elif pair[0] == available_id and total is not None:
                    pair[1] = total * (1.0 - value / FULL)
        rewritten.append({**line, "values": values})
    return rewritten


def transform(
    lines: list[Line], name: str, scale: float, rise: Rise | None, ceiling: float
) -> list[Line] | None:
    used_id = _series_id(lines, USED)
    if used_id is None:
        raise AugmentError(f"the trace has no {USED} series")
    ticks = [line for line in lines if line.get("trace") == "tick"]
    shifted = _shifted([_value(tick, used_id) for tick in ticks], name, scale, rise, ceiling)
    if shifted is None:
        return None
    return _rewrite(lines, shifted, used_id, _series_id(lines, AVAILABLE), _series_id(lines, TOTAL))


def _has_memory_fault(run: Path) -> bool:
    timeline = run / TIMELINE_FILE
    if not timeline.is_file():
        return False
    return any(MEMORY in fault.domains for fault in read_timeline(timeline).faults)


def _write(run: Path, lines: list[Line], out: Path) -> None:
    out.mkdir(parents=True)
    with (out / TRACE_FILE).open("w", encoding="utf-8") as handle:
        for line in lines:
            handle.write(json.dumps(line, separators=(",", ":")) + "\n")
    timeline = run / TIMELINE_FILE
    if timeline.is_file():
        shutil.copyfile(timeline, out / TIMELINE_FILE)


def augment_runs(source: Path, target: Path, plan: Plan) -> Outcome:
    plan.validate()
    if not source.is_dir():
        raise AugmentError(f"{source} is not a directory")
    runs = sorted(entry for entry in source.iterdir() if (entry / TRACE_FILE).is_file())
    if not runs:
        raise AugmentError(f"{source} has no subdirectory with a {TRACE_FILE}")
    if target.exists() and any(target.iterdir()):
        raise AugmentError(f"{target} is not empty")
    target.mkdir(parents=True, exist_ok=True)
    written = skipped = 0
    for run in runs:
        lines = read_lines(run / TRACE_FILE)
        jobs: list[tuple[str, float, Rise | None]] = [
            (variant_name(run.name, index, scale), scale, None)
            for index in range(plan.copies)
            for scale in plan.scales
        ]
        if not _has_memory_fault(run):
            jobs += [
                (benign_name(run.name, index, size, ramp), 1.0, Rise(size, ramp))
                for index in range(plan.benign_copies)
                for size in plan.sizes
                for ramp in plan.ramps
            ]
        for name, scale, rise in jobs:
            try:
                changed = transform(lines, name, scale, rise, plan.ceiling)
            except AugmentError as error:
                raise AugmentError(f"{run.name}: {error}") from error
            if changed is None:
                skipped += 1
                continue
            _write(run, changed, target / name)
            written += 1
    return Outcome(written, skipped)


def arguments() -> argparse.ArgumentParser:
    defaults = Plan()
    parser = argparse.ArgumentParser(add_help=False)
    parser.add_argument(
        "--runs",
        type=Path,
        required=True,
        metavar="DIR",
        help="a directory whose subdirectories are runs, each with a trace.jsonl "
        "and a timeline.toml",
    )
    parser.add_argument(
        "--out", type=Path, required=True, metavar="DIR", help="a missing or empty directory"
    )
    parser.add_argument(
        "--copies",
        type=int,
        default=defaults.copies,
        help="copies of each run at each scale, each shifted by its own amount "
        f"({defaults.copies})",
    )
    parser.add_argument(
        "--scale",
        type=float,
        action="append",
        help="a factor for the rise of mem.used_percent around its baseline; repeatable "
        "(1, 0.5 and 0.25)",
    )
    parser.add_argument(
        "--benign-copies",
        type=int,
        default=defaults.benign_copies,
        help="copies of each run without a memory fault for each benign rise "
        f"({defaults.benign_copies})",
    )
    parser.add_argument(
        "--rise",
        type=float,
        action="append",
        help="the size of a benign rise, in points of mem.used_percent; repeatable (5 and 12)",
    )
    parser.add_argument(
        "--ramp",
        type=int,
        action="append",
        help="the rounds that a benign rise takes; repeatable (1 and 6)",
    )
    parser.add_argument(
        "--ceiling",
        type=float,
        default=defaults.ceiling,
        help=f"the highest mem.used_percent that a copy may reach ({defaults.ceiling:g})",
    )
    return parser


def run(options: argparse.Namespace) -> int:
    defaults = Plan()
    plan = Plan(
        copies=options.copies,
        scales=tuple(options.scale) if options.scale else defaults.scales,
        benign_copies=options.benign_copies,
        sizes=tuple(options.rise) if options.rise else defaults.sizes,
        ramps=tuple(options.ramp) if options.ramp else defaults.ramps,
        ceiling=options.ceiling,
    )
    try:
        outcome = augment_runs(options.runs, options.out, plan)
    except (AugmentError, TimelineError, OSError) as error:
        sys.stderr.write(f"error: {error}\n")
        return USAGE_ERROR
    sys.stdout.write(
        f"wrote {outcome.written} runs to {options.out}, "
        f"skipped {outcome.skipped} that would pass {plan.ceiling:g}%\n"
    )
    return 0
