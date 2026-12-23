import datetime
from collections.abc import Mapping
from dataclasses import dataclass

TRAJECTORY_SCHEMA = 1
ROLES = ("reasoner", "coder", "verifier")
MESSAGE_ROLES = ("system", "user", "assistant", "tool")
EVENT_TYPES = ("message", "tool_call", "observation", "approval", "error")
APPROVAL_DECISIONS = ("approved", "denied", "expired")
APPROVAL_ACTORS = ("operator", "policy")
VERDICTS = ("accept", "reject", "inconclusive", "none")
ACCEPTANCE = ("accepted", "rejected", "none")
CONCLUSIVE_VERDICTS = ("accept", "reject")

JsonValue = None | bool | int | float | str | list["JsonValue"] | dict[str, "JsonValue"]


class RecordError(ValueError):
    def __init__(self, line: int, message: str) -> None:
        super().__init__(f"line {line}: {message}")
        self.line = line
        self.reason = message


@dataclass(frozen=True)
class Limits:
    max_line_bytes: int = 1_048_576
    max_events: int = 1_000
    max_field_length: int = 65_536
    max_excerpt_length: int = 4_096
    max_json_depth: int = 12
    max_json_nodes: int = 10_000
    max_patches: int = 64
    max_reports: int = 64
    max_records: int = 1_000_000

    def __post_init__(self) -> None:
        for name, value in vars(self).items():
            if value < 1:
                raise ValueError(f"the limit {name} must be at least 1")


DEFAULT_LIMITS = Limits()


@dataclass(frozen=True)
class Identity:
    role: str
    model: str
    provider: str
    harness_version: str
    tool_catalog_hash: str
    seed: int | None
    task_id: str
    created_at: datetime.datetime | None


@dataclass(frozen=True)
class Message:
    role: str
    content: str


@dataclass(frozen=True)
class ToolCall:
    id: str
    name: str
    arguments: Mapping[str, JsonValue]


@dataclass(frozen=True)
class Observation:
    call_id: str
    sha256: str
    size: int
    excerpt: str
    truncated: bool


@dataclass(frozen=True)
class Approval:
    call_id: str
    decision: str
    actor: str


@dataclass(frozen=True)
class ErrorEvent:
    kind: str
    message: str


Event = Message | ToolCall | Observation | Approval | ErrorEvent


@dataclass(frozen=True)
class Patch:
    diff: str


@dataclass(frozen=True)
class Report:
    kind: str
    content: str


@dataclass(frozen=True)
class Outputs:
    final_answer: str | None
    patches: tuple[Patch, ...]
    reports: tuple[Report, ...]


@dataclass(frozen=True)
class SuiteCounts:
    passed: int
    failed: int


@dataclass(frozen=True)
class Outcomes:
    tests_before: SuiteCounts | None
    tests_after: SuiteCounts | None
    regression: bool | None
    patch_applied: bool | None
    verifier_verdict: str
    human_acceptance: str
    verified: bool

    @property
    def accepted(self) -> bool:
        return (
            self.verified
            and self.verifier_verdict == "accept"
            and self.regression is not True
            and self.human_acceptance != "rejected"
        )

    @property
    def failed(self) -> bool:
        return self.verified and self.verifier_verdict == "reject"


@dataclass(frozen=True)
class Cost:
    input_tokens: int
    output_tokens: int
    tool_calls: int
    wall_seconds: float


@dataclass(frozen=True)
class Repository:
    id: str
    license: str


@dataclass(frozen=True)
class Incident:
    id: str
    source: str


@dataclass(frozen=True)
class Producer:
    model: str
    terms: str


@dataclass(frozen=True)
class Provenance:
    repository: Repository | None
    incident: Incident | None
    producer: Producer


@dataclass(frozen=True)
class RedactionNote:
    applied: bool
    replacements: Mapping[str, int]


@dataclass(frozen=True)
class Trajectory:
    id: str
    identity: Identity
    events: tuple[Event, ...]
    outputs: Outputs
    outcomes: Outcomes
    cost: Cost
    provenance: Provenance
    redaction: RedactionNote

    @property
    def task_text(self) -> str:
        for event in self.events:
            if isinstance(event, Message) and event.role == "user":
                return event.content
        return ""

    @property
    def patch_texts(self) -> tuple[str, ...]:
        return tuple(patch.diff for patch in self.outputs.patches)
