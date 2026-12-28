import json
from collections.abc import Sequence
from dataclasses import dataclass
from typing import Protocol

from .timeline import Fault, Timeline
from .trace import Trace

NOT_RUN = "not run: model not available on this host"
TOP_K = 3
MINIMUM_POINTS = 2
MAXIMUM_MECHANISMS = 20

PROMPT = (
    "You are shown a raw dump of the metrics of one Linux host around an incident. "
    "Decide which mechanism class caused it. "
    "Reply with one JSON object and nothing else, with the keys "
    '"mechanisms" (a list of the most likely classes, best first, chosen from the list below), '
    '"culprit" (the name of the entity at fault, or null) and '
    '"undetermined" (true if the dump does not allow a conclusion).'
)


class RawDumpReasoner(Protocol):
    def diagnose(self, prompt: str) -> str: ...


@dataclass(frozen=True)
class DumpConfig:
    points: int = 30
    max_series: int = 400
    max_chars: int = 48_000
    context_factor: float = 1.0

    def __post_init__(self) -> None:
        if (
            self.points < MINIMUM_POINTS
            or self.max_series < 1
            or self.max_chars < 1
            or self.context_factor < 0
        ):
            raise ValueError("a dump keeps at least two points, one series and one character")


@dataclass(frozen=True)
class Diagnosis:
    mechanisms: tuple[str, ...]
    culprit: str | None
    undetermined: bool


@dataclass(frozen=True)
class Judgement:
    fault: Fault
    diagnosis: Diagnosis | None


@dataclass(frozen=True)
class DiagnosisScore:
    cases: int
    unparsed: int
    undetermined: int
    top1: float | None
    top3: float | None
    culprit_hit: float | None
    undetermined_rate: float | None
    unparsed_rate: float | None
    reason: str | None


def _pick(values: Sequence[float], points: int) -> list[float]:
    if len(values) <= points:
        return list(values)
    step = (len(values) - 1) / (points - 1)
    return [values[round(index * step)] for index in range(points)]


def render_dump(trace: Trace, start: int, end: int, config: DumpConfig | None = None) -> str:
    config = config or DumpConfig()
    ticks = [tick for tick in trace.ticks if start <= tick.at <= end]
    columns: dict[str, list[float]] = {}
    for tick in ticks:
        for series, value in tick.values.items():
            label = f"{series.render()} [{series.unit}, {series.kind}]"
            columns.setdefault(label, []).append(value)
    lines = [
        f"# {len(ticks)} samples, one every {trace.header.interval_ms} ms; "
        f"each series shows at most {config.points} of them, evenly spaced, oldest first"
    ]
    used = len(lines[0])
    omitted = 0
    for number, label in enumerate(sorted(columns)):
        shown = " ".join(format(value, ".6g") for value in _pick(columns[label], config.points))
        line = f"{label}: {shown}"
        if number >= config.max_series or used + len(line) + 1 > config.max_chars:
            omitted = len(columns) - number
            break
        lines.append(line)
        used += len(line) + 1
    if omitted:
        lines.append(f"# {omitted} series omitted to fit the size limit")
    return "\n".join(lines) + "\n"


def build_prompt(dump: str, mechanisms: Sequence[str]) -> str:
    return f"{PROMPT}\n\nMechanism classes: {', '.join(sorted(mechanisms))}\n\n{dump}"


def parse_diagnosis(reply: str) -> Diagnosis | None:
    begin, finish = reply.find("{"), reply.rfind("}")
    if begin < 0 or finish < begin:
        return None
    try:
        document = json.loads(reply[begin : finish + 1])
    except json.JSONDecodeError:
        return None
    if not isinstance(document, dict):
        return None
    raw = document.get("mechanisms", [])
    culprit = document.get("culprit")
    undetermined = document.get("undetermined", False)
    if (
        not isinstance(raw, list)
        or len(raw) > MAXIMUM_MECHANISMS
        or not all(isinstance(item, str) and item.strip() for item in raw)
        or not (culprit is None or isinstance(culprit, str))
        or not isinstance(undetermined, bool)
    ):
        return None
    mechanisms = tuple(item.strip().lower() for item in raw)
    if not mechanisms and not undetermined:
        return None
    return Diagnosis(mechanisms, culprit.strip() if culprit else None, undetermined)


def diagnose_run(
    reasoner: RawDumpReasoner,
    trace: Trace,
    timeline: Timeline,
    mechanisms: Sequence[str],
    config: DumpConfig | None = None,
) -> tuple[Judgement, ...]:
    config = config or DumpConfig()
    judgements = []
    for fault in timeline.faults:
        length = fault.window_end - fault.window_start
        start = fault.window_start - round(length * config.context_factor)
        dump = render_dump(trace, start, fault.window_end, config)
        reply = reasoner.diagnose(build_prompt(dump, mechanisms))
        judgements.append(Judgement(fault, parse_diagnosis(reply)))
    return tuple(judgements)


def _share(hits: int, total: int) -> float | None:
    return hits / total if total else None


def score_judgements(judgements: Sequence[Judgement]) -> DiagnosisScore:
    cases = len(judgements)
    if not cases:
        return DiagnosisScore(
            0, 0, 0, None, None, None, None, None, "there are no faults to diagnose"
        )
    top1 = top3 = culprits = with_culprit = unparsed = undetermined = 0
    for item in judgements:
        diagnosis = item.diagnosis
        if item.fault.entities:
            with_culprit += 1
        if diagnosis is None:
            unparsed += 1
            continue
        if diagnosis.undetermined:
            undetermined += 1
            continue
        ranked = diagnosis.mechanisms
        top1 += 1 if ranked[:1] == (item.fault.mechanism,) else 0
        top3 += 1 if item.fault.mechanism in ranked[:TOP_K] else 0
        if item.fault.entities and diagnosis.culprit in item.fault.entities:
            culprits += 1
    return DiagnosisScore(
        cases=cases,
        unparsed=unparsed,
        undetermined=undetermined,
        top1=top1 / cases,
        top3=top3 / cases,
        culprit_hit=_share(culprits, with_culprit),
        undetermined_rate=undetermined / cases,
        unparsed_rate=unparsed / cases,
        reason=None,
    )
