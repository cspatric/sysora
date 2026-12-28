import datetime
from collections.abc import Mapping
from dataclasses import dataclass

CARD_SCHEMA = 1
CARD_KINDS = ("traces", "trajectories")
CARD_SOURCES = ("lab", "real", "synthetic", "mixed")
PURPOSES = ("sft", "preference", "analysis")
TRAINING_PURPOSES = ("sft", "preference")


class CardError(ValueError):
    pass


class UnreadableCardError(CardError):
    pass


@dataclass(frozen=True)
class Synthetic:
    generator: str
    seed: int


@dataclass(frozen=True)
class Recording:
    tool: str
    tool_version: str
    interval_ms: int
    start: datetime.date | None
    end: datetime.date | None


@dataclass(frozen=True)
class HostClass:
    name: str
    count: int
    description: str
    cpu_cores: int | None
    memory_mib: int | None
    os: str | None
    kernel: str | None


@dataclass(frozen=True)
class InjectedFault:
    mechanism: str
    domain: str
    runs: tuple[str, ...]
    description: str | None


@dataclass(frozen=True)
class RunSplit:
    name: str
    runs: tuple[str, ...]


@dataclass(frozen=True)
class Common:
    name: str
    version: str
    created: datetime.date
    description: str
    license: str
    source: str
    privacy: str
    known_gaps: tuple[str, ...]
    synthetic: Synthetic | None


@dataclass(frozen=True)
class TraceCard:
    common: Common
    recording: Recording
    hosts: tuple[HostClass, ...]
    faults: tuple[InjectedFault, ...]
    runs: tuple[str, ...]
    run_count: int
    fault_free_runs: tuple[str, ...]
    split_rule: str
    splits: tuple[RunSplit, ...]


@dataclass(frozen=True)
class Generator:
    model: str
    provider: str
    terms: str
    license: str
    terms_note: str
    trajectories: int


@dataclass(frozen=True)
class RepositoryEntry:
    id: str
    license: str
    trajectories: int


@dataclass(frozen=True)
class IncidentEntry:
    id: str
    source: str


@dataclass(frozen=True)
class GatesApplied:
    terms: bool
    license: bool
    poisoning: bool
    privacy: bool
    contamination: bool
    allow_restricted_terms: bool
    contamination_references: tuple[str, ...]


@dataclass(frozen=True)
class RedactionSummary:
    reviewed: bool
    replacements: Mapping[str, int]


@dataclass(frozen=True)
class GroupSplit:
    name: str
    repositories: tuple[str, ...]
    incidents: tuple[str, ...]
    trajectories: int


@dataclass(frozen=True)
class TrajectoryCard:
    common: Common
    purpose: str
    trajectories: int
    generators: tuple[Generator, ...]
    repositories: tuple[RepositoryEntry, ...]
    incidents: tuple[IncidentEntry, ...]
    gates: GatesApplied
    redaction: RedactionSummary
    split_rule: str
    splits: tuple[GroupSplit, ...]


Card = TraceCard | TrajectoryCard
