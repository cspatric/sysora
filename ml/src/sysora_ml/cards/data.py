import datetime
from collections import Counter
from pathlib import Path

from ..evaluation.timeline import read_timeline
from ..evaluation.trace import TraceReader
from ..training.runs import TIMELINE_FILE, TRACE_FILE
from ..trajectories.reader import Rejected, scan_file
from ..trajectories.record import Trajectory
from .check import preview
from .model import Card, TraceCard, TrajectoryCard

MILLISECONDS = 1_000


def _run_problems(card: TraceCard, directory: Path, name: str) -> list[str]:
    problems: list[str] = []
    try:
        with TraceReader.open(directory / name / TRACE_FILE) as reader:
            header = reader.header
    except (ValueError, OSError) as error:
        return [f"run {name}: {error}"]
    recording = card.recording
    if header.interval_ms != recording.interval_ms:
        problems.append(
            f"run {name} was recorded every {header.interval_ms} ms, "
            f"and the card says {recording.interval_ms} ms"
        )
    if header.version != recording.tool_version:
        problems.append(
            f"run {name} was written by version {header.version}, "
            f"and the card says {recording.tool_version}"
        )
    started = datetime.datetime.fromtimestamp(header.started_at / MILLISECONDS, datetime.UTC).date()
    if (recording.start and started < recording.start) or (
        recording.end and started > recording.end
    ):
        problems.append(
            f"run {name} started on {started}, outside the recording period of the card"
        )
    problems.extend(_timeline_problems(card, directory / name / TIMELINE_FILE, name))
    return problems


def _timeline_problems(card: TraceCard, path: Path, name: str) -> list[str]:
    declared = [fault for fault in card.faults if name in fault.runs]
    mechanisms: dict[str, frozenset[str]] = {}
    if path.is_file():
        try:
            timeline = read_timeline(path)
        except (ValueError, OSError) as error:
            return [f"run {name}: {error}"]
        for recorded in timeline.faults:
            mechanisms[recorded.mechanism] = (
                mechanisms.get(recorded.mechanism, frozenset()) | recorded.domains
            )
    problems: list[str] = []
    if name in card.fault_free_runs and mechanisms:
        problems.append(f"run {name} is fault free in the card, and its timeline has faults")
    for fault in declared:
        if not path.is_file():
            problems.append(
                f"run {name} has the fault {fault.mechanism} in the card and no {TIMELINE_FILE}"
            )
        elif fault.mechanism not in mechanisms:
            problems.append(
                f"run {name} has the fault {fault.mechanism} in the card and not in its timeline"
            )
        elif mechanisms[fault.mechanism] and fault.domain not in mechanisms[fault.mechanism]:
            problems.append(
                f"run {name}: the timeline does not give the domain {fault.domain} "
                f"to {fault.mechanism}"
            )
    unlisted = set(mechanisms) - {fault.mechanism for fault in declared}
    if unlisted:
        problems.append(
            f"run {name} has timeline faults that the card does not list for it: "
            f"{preview(unlisted)}"
        )
    return problems


def check_trace_data(card: TraceCard, directory: Path) -> list[str]:
    if not directory.is_dir():
        return [f"{directory} is not a directory"]
    present = {entry.name for entry in directory.iterdir() if (entry / TRACE_FILE).is_file()}
    declared = set(card.runs)
    problems: list[str] = []
    if declared - present:
        problems.append(
            f"runs without a {TRACE_FILE} in the data directory: {preview(declared - present)}"
        )
    if present - declared:
        problems.append(
            f"runs in the data directory that the card does not list: {preview(present - declared)}"
        )
    for name in sorted(declared & present):
        problems.extend(_run_problems(card, directory, name))
    return problems


class _Survey:
    def __init__(self, card: TrajectoryCard) -> None:
        self.card = card
        self.repository_split = {name: s.name for s in card.splits for name in s.repositories}
        self.incident_split = {name: s.name for s in card.splits for name in s.incidents}
        self.licenses = {entry.id: entry.license for entry in card.repositories}
        self.sources = {entry.id: entry.source for entry in card.incidents}
        self.terms = {generator.model: generator.terms for generator in card.generators}
        self.problems: list[str] = []
        self.total = 0
        self.per_split: Counter[str] = Counter()
        self.per_model: Counter[str] = Counter()
        self.per_repository: Counter[str] = Counter()
        self.incidents: set[str] = set()
        self.replacements: Counter[str] = Counter()
        self.unredacted = 0
        self.strays: dict[str, set[str]] = {
            "repositories": set(),
            "incidents": set(),
            "models": set(),
        }

    def _repository(self, record: Trajectory) -> set[str]:
        repository = record.provenance.repository
        if repository is None:
            return set()
        self.per_repository[repository.id] += 1
        if repository.id not in self.licenses:
            self.strays["repositories"].add(repository.id)
            return set()
        if self.licenses[repository.id] != repository.license:
            self.problems.append(
                f"trajectory {record.id!r} gives another license to {repository.id!r}"
            )
        return {self.repository_split[repository.id]}

    def _incident(self, record: Trajectory) -> set[str]:
        incident = record.provenance.incident
        if incident is None:
            return set()
        self.incidents.add(incident.id)
        if incident.id not in self.sources:
            self.strays["incidents"].add(incident.id)
            return set()
        if self.sources[incident.id] != incident.source:
            self.problems.append(
                f"trajectory {record.id!r} gives another source to {incident.id!r}"
            )
        return {self.incident_split[incident.id]}

    def add(self, record: Trajectory) -> None:
        self.total += 1
        homes = self._repository(record) | self._incident(record)
        if len(homes) > 1:
            self.problems.append(
                f"trajectory {record.id!r} has a repository and an incident in different splits"
            )
        self.per_split.update(homes)
        self.replacements.update(record.redaction.replacements)
        self.unredacted += not record.redaction.applied
        producer = record.provenance.producer
        self.per_model[producer.model] += 1
        if producer.model not in self.terms:
            self.strays["models"].add(producer.model)
        elif self.terms[producer.model] != producer.terms:
            self.problems.append(
                f"trajectory {record.id!r} gives other terms to {producer.model!r}"
            )

    def _count(self, label: str, found: int, said: int) -> None:
        if found != said:
            self.problems.append(
                f"{label} has {found} trajectories in the data, and the card says {said}"
            )

    def finish(self) -> list[str]:
        for label, names in self.strays.items():
            if names:
                self.problems.append(
                    f"the data has {label} that the card does not declare: {preview(names)}"
                )
        self._count("the card", self.total, self.card.trajectories)
        for split in self.card.splits:
            self._count(f"split {split.name}", self.per_split[split.name], split.trajectories)
        for generator in self.card.generators:
            self._count(
                f"generator {generator.model!r}",
                self.per_model[generator.model],
                generator.trajectories,
            )
        for entry in self.card.repositories:
            self._count(
                f"repository {entry.id!r}", self.per_repository[entry.id], entry.trajectories
            )
        if self.card.gates.privacy and self.unredacted:
            self.problems.append(
                f"{self.unredacted} trajectories in the data did not go through redaction"
            )
        said = self.card.redaction.replacements
        for kind in sorted(set(said) | set(self.replacements)):
            if said.get(kind, 0) != self.replacements[kind]:
                self.problems.append(
                    f"the data records {self.replacements[kind]} {kind} replacements, "
                    f"and the card says {said.get(kind, 0)}"
                )
        absent = {entry.id for entry in self.card.incidents} - self.incidents
        if absent:
            self.problems.append(f"incidents of the card that no trajectory has: {preview(absent)}")
        return self.problems


def check_trajectory_data(card: TrajectoryCard, directory: Path) -> list[str]:
    if not directory.is_dir():
        return [f"{directory} is not a directory"]
    files = sorted(directory.glob("*.jsonl"))
    if not files:
        return [f"{directory} has no .jsonl file"]
    survey = _Survey(card)
    seen: set[str] = set()
    for file in files:
        for item in scan_file(file):
            if isinstance(item, Rejected):
                survey.problems.append(f"{file.name}:{item.error.line}: {item.error.reason}")
            elif item.record.id in seen:
                survey.problems.append(
                    f"{file.name}:{item.line}: repeats the trajectory id {item.record.id!r}"
                )
            else:
                seen.add(item.record.id)
                survey.add(item.record)
    return survey.finish()


def check_data(card: Card, directory: Path) -> list[str]:
    if isinstance(card, TraceCard):
        return check_trace_data(card, directory)
    return check_trajectory_data(card, directory)
