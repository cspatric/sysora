import datetime
import math
import re
from collections.abc import Mapping
from typing import Any

from ..provenance import IDENTIFIER, INCIDENT_SOURCES, TERMS, is_license_like
from ..strict import Problems, Section
from .record import (
    ACCEPTANCE,
    APPROVAL_ACTORS,
    APPROVAL_DECISIONS,
    CONCLUSIVE_VERDICTS,
    EVENT_TYPES,
    MESSAGE_ROLES,
    ROLES,
    TRAJECTORY_SCHEMA,
    VERDICTS,
    Approval,
    Cost,
    ErrorEvent,
    Event,
    Identity,
    Incident,
    JsonValue,
    Limits,
    Message,
    Observation,
    Outcomes,
    Outputs,
    Patch,
    Producer,
    Provenance,
    RecordError,
    RedactionNote,
    Report,
    Repository,
    SuiteCounts,
    ToolCall,
    Trajectory,
)

SHA256 = re.compile(r"[0-9a-f]{64}")
TOOL_NAME = re.compile(r"[A-Za-z][A-Za-z0-9_.:\-]{0,127}")
LABEL_LIMIT = 256
MAXIMUM_SEED = 2**63 - 1
MAXIMUM_COUNT = 2**53
MAXIMUM_KEY_LENGTH = 256


class _InvalidError(ValueError):
    pass


def _json_value(value: object, limits: Limits, budget: list[int], depth: int) -> JsonValue:
    budget[0] -= 1
    if budget[0] < 0:
        raise _InvalidError(f"holds more than {limits.max_json_nodes} values")
    if value is None or isinstance(value, bool | int):
        return value
    if isinstance(value, float):
        if not math.isfinite(value):
            raise _InvalidError("holds a number that is not finite")
        return value
    if isinstance(value, str):
        if len(value) > limits.max_field_length:
            raise _InvalidError(f"holds a string longer than {limits.max_field_length} characters")
        return value
    if depth >= limits.max_json_depth:
        raise _InvalidError(f"nests deeper than {limits.max_json_depth} levels")
    if isinstance(value, list):
        return [_json_value(item, limits, budget, depth + 1) for item in value]
    if isinstance(value, dict):
        return _json_object(value, limits, budget, depth)
    raise _InvalidError(f"holds a {type(value).__name__}")


def _json_object(
    value: Mapping[Any, Any], limits: Limits, budget: list[int], depth: int
) -> dict[str, JsonValue]:
    found: dict[str, JsonValue] = {}
    for key, item in value.items():
        if not isinstance(key, str) or len(key) > MAXIMUM_KEY_LENGTH:
            raise _InvalidError("holds a key that is not a short string")
        found[key] = _json_value(item, limits, budget, depth + 1)
    return found


def _arguments(table: Section, limits: Limits) -> dict[str, JsonValue]:
    value = table.raw("arguments")
    if not isinstance(value, dict):
        if value is not None:
            table.problems.add(f"{table.name('arguments')} must be an object")
        return {}
    try:
        return _json_object(value, limits, [limits.max_json_nodes], 0)
    except _InvalidError as error:
        table.problems.add(f"{table.name('arguments')} {error}")
        return {}


def _text(table: Section, key: str, limits: Limits) -> str:
    return table.text(key, limit=limits.max_field_length, allow_empty=True)


def _identifier(table: Section, key: str) -> str:
    return table.pattern(key, IDENTIFIER, "a plain name of letters, digits, dots and dashes")


def _timestamp(table: Section, key: str) -> datetime.datetime | None:
    text = table.optional_text(key, limit=64)
    if text is None:
        return None
    try:
        moment = datetime.datetime.fromisoformat(text)
    except ValueError:
        moment = None
    if moment is None or moment.tzinfo is None:
        table.problems.add(
            f"{table.name(key)} must be an ISO 8601 time with a zone, such as 2026-12-18T10:00:00Z"
        )
        return None
    return moment.astimezone(datetime.UTC)


def _identity(root: Section) -> Identity:
    table = root.table("identity")
    return Identity(
        role=table.choice("role", ROLES),
        model=table.text("model", limit=LABEL_LIMIT),
        provider=table.text("provider", limit=LABEL_LIMIT),
        harness_version=table.text("harness_version", limit=LABEL_LIMIT),
        tool_catalog_hash=table.pattern("tool_catalog_hash", SHA256, "64 lowercase hex digits"),
        seed=table.optional_integer("seed", minimum=0, maximum=MAXIMUM_SEED),
        task_id=_identifier(table, "task_id"),
        created_at=_timestamp(table, "created_at"),
    )


def _event(table: Section, limits: Limits) -> Event | None:
    kind = table.choice("type", EVENT_TYPES)
    if kind == "message":
        return Message(
            role=table.choice("role", MESSAGE_ROLES), content=_text(table, "content", limits)
        )
    if kind == "tool_call":
        return ToolCall(
            id=_identifier(table, "id"),
            name=table.pattern("name", TOOL_NAME, "a tool name such as fs.read"),
            arguments=_arguments(table, limits),
        )
    if kind == "observation":
        return Observation(
            call_id=_identifier(table, "call_id"),
            sha256=table.pattern("sha256", SHA256, "64 lowercase hex digits"),
            size=table.integer("bytes", maximum=MAXIMUM_COUNT),
            excerpt=table.text("excerpt", limit=limits.max_excerpt_length, allow_empty=True),
            truncated=table.flag("truncated"),
        )
    if kind == "approval":
        return Approval(
            call_id=_identifier(table, "call_id"),
            decision=table.choice("decision", APPROVAL_DECISIONS),
            actor=table.choice("actor", APPROVAL_ACTORS),
        )
    if kind == "error":
        return ErrorEvent(kind=_identifier(table, "kind"), message=_text(table, "message", limits))
    return None


def _events(root: Section, limits: Limits) -> tuple[Event, ...]:
    before = len(root.problems)
    found: list[Event] = []
    for table in root.tables("events", items=limits.max_events):
        event = _event(table, limits)
        if event is not None:
            found.append(event)
    if not found and len(root.problems) == before:
        root.problems.add("events needs at least one event")
    return tuple(found)


def _outputs(root: Section, limits: Limits) -> Outputs:
    table = root.table("outputs")
    patches = tuple(
        Patch(diff=_text(entry, "diff", limits))
        for entry in table.tables("patches", items=limits.max_patches, required=False)
    )
    reports = tuple(
        Report(kind=_identifier(entry, "kind"), content=_text(entry, "content", limits))
        for entry in table.tables("reports", items=limits.max_reports, required=False)
    )
    answer = table.optional_text("final_answer", limit=limits.max_field_length, allow_empty=True)
    return Outputs(final_answer=answer, patches=patches, reports=reports)


def _suite(outcomes: Section, key: str) -> SuiteCounts | None:
    table = outcomes.optional_table(key)
    if table is None:
        return None
    return SuiteCounts(
        passed=table.integer("passed", maximum=MAXIMUM_COUNT),
        failed=table.integer("failed", maximum=MAXIMUM_COUNT),
    )


def _outcomes(root: Section) -> Outcomes:
    table = root.table("outcomes")
    return Outcomes(
        tests_before=_suite(table, "tests_before"),
        tests_after=_suite(table, "tests_after"),
        regression=table.nullable_flag("regression"),
        patch_applied=table.nullable_flag("patch_applied"),
        verifier_verdict=table.choice("verifier_verdict", VERDICTS),
        human_acceptance=table.choice("human_acceptance", ACCEPTANCE),
        verified=table.flag("verified"),
    )


def _cost(root: Section) -> Cost:
    table = root.table("cost")
    return Cost(
        input_tokens=table.integer("input_tokens", maximum=MAXIMUM_COUNT),
        output_tokens=table.integer("output_tokens", maximum=MAXIMUM_COUNT),
        tool_calls=table.integer("tool_calls", maximum=MAXIMUM_COUNT),
        wall_seconds=table.number("wall_seconds", minimum=0.0),
    )


def _license(table: Section) -> str:
    found = table.text("license", limit=LABEL_LIMIT)
    if found and not is_license_like(found):
        table.problems.add(f"{table.name('license')} must be an SPDX expression or LicenseRef-*")
        return ""
    return found


def _provenance(root: Section) -> Provenance:
    table = root.table("provenance")
    repository = table.optional_table("repository")
    incident = table.optional_table("incident")
    producer = table.table("producer")
    return Provenance(
        repository=(
            None
            if repository is None
            else Repository(_identifier(repository, "id"), _license(repository))
        ),
        incident=(
            None
            if incident is None
            else Incident(_identifier(incident, "id"), incident.choice("source", INCIDENT_SOURCES))
        ),
        producer=Producer(
            model=producer.text("model", limit=LABEL_LIMIT), terms=producer.choice("terms", TERMS)
        ),
    )


def _redaction(root: Section) -> RedactionNote:
    table = root.optional_table("redaction")
    if table is None:
        return RedactionNote(applied=False, replacements={})
    return RedactionNote(
        applied=table.flag("applied"),
        replacements=table.counts("replacements", None, optional=True),
    )


def _consistency(
    events: tuple[Event, ...], outcomes: Outcomes, provenance: Provenance
) -> list[str]:
    problems: list[str] = []
    calls: set[str] = set()
    for index, event in enumerate(events):
        if isinstance(event, ToolCall):
            if event.id in calls:
                problems.append(f"events[{index}] repeats the tool call id {event.id!r}")
            calls.add(event.id)
        elif isinstance(event, Observation | Approval) and event.call_id not in calls:
            problems.append(
                f"events[{index}] refers to the tool call {event.call_id!r}, "
                "which has not been made"
            )
    if outcomes.verified and outcomes.verifier_verdict not in CONCLUSIVE_VERDICTS:
        problems.append("outcomes.verified needs a verifier_verdict of accept or reject")
    if outcomes.verifier_verdict == "accept" and outcomes.regression is True:
        problems.append("outcomes accept a trajectory that has a regression")
    if outcomes.verifier_verdict == "accept" and outcomes.patch_applied is False:
        problems.append("outcomes accept a trajectory whose patch did not apply")
    if provenance.repository is None and provenance.incident is None:
        problems.append(
            "provenance needs a repository or an incident, which is what splits group by"
        )
    return problems


def parse_record(document: object, limits: Limits, line: int = 1) -> Trajectory:
    problems = Problems()
    root = Section(document, "", problems, null_is_missing=True)
    schema = root.integer("schema")
    if root.has("schema") and schema != TRAJECTORY_SCHEMA:
        raise RecordError(
            line, f"schema is {schema}, and this reader reads schema {TRAJECTORY_SCHEMA}"
        )
    identifier = _identifier(root, "id")
    identity = _identity(root)
    events = _events(root, limits)
    outputs = _outputs(root, limits)
    outcomes = _outcomes(root)
    cost = _cost(root)
    provenance = _provenance(root)
    redaction = _redaction(root)
    root.finish()
    if not problems:
        problems.items.extend(_consistency(events, outcomes, provenance))
    problems.raise_if_any(lambda message: RecordError(line, message))
    return Trajectory(identifier, identity, events, outputs, outcomes, cost, provenance, redaction)
