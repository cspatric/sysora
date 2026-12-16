from dataclasses import dataclass
from pathlib import Path

from ..evaluation.timeline import Timeline, read_timeline
from ..evaluation.trace import Trace, load_trace
from ..teacher.files import TEACHER_FILE, TeacherFile, read_teacher

TRACE_FILE = "trace.jsonl"
TIMELINE_FILE = "timeline.toml"


class RunError(ValueError):
    pass


@dataclass(frozen=True)
class Run:
    name: str
    trace: Trace
    timeline: Timeline | None = None
    teacher: TeacherFile | None = None


def load_run(
    name: str, trace: Path, timeline: Path | None = None, teacher: Path | None = None
) -> Run:
    if not name.strip():
        raise RunError("a run needs a name")
    return Run(
        name=name,
        trace=load_trace(trace),
        timeline=read_timeline(timeline) if timeline is not None else None,
        teacher=read_teacher(teacher) if teacher is not None else None,
    )


def discover_runs(directory: Path, teacher_file: str = TEACHER_FILE) -> list[Run]:
    if not directory.is_dir():
        raise RunError(f"{directory} is not a directory")
    runs: list[Run] = []
    for entry in sorted(directory.iterdir()):
        trace = entry / TRACE_FILE
        if not entry.is_dir() or not trace.is_file():
            continue
        timeline = entry / TIMELINE_FILE
        teacher = entry / teacher_file
        runs.append(
            load_run(
                entry.name,
                trace,
                timeline if timeline.is_file() else None,
                teacher if teacher.is_file() else None,
            )
        )
    if not runs:
        raise RunError(f"{directory} has no subdirectory with a {TRACE_FILE}")
    return runs
