import json
from collections.abc import Iterable
from pathlib import Path
from typing import Any

from .record import (
    TRAJECTORY_SCHEMA,
    Approval,
    ErrorEvent,
    Event,
    Message,
    Observation,
    SuiteCounts,
    ToolCall,
    Trajectory,
)


def _event(event: Event) -> dict[str, Any]:
    if isinstance(event, Message):
        return {"type": "message", "role": event.role, "content": event.content}
    if isinstance(event, ToolCall):
        return {
            "type": "tool_call",
            "id": event.id,
            "name": event.name,
            "arguments": event.arguments,
        }
    if isinstance(event, Observation):
        return {
            "type": "observation",
            "call_id": event.call_id,
            "sha256": event.sha256,
            "bytes": event.size,
            "excerpt": event.excerpt,
            "truncated": event.truncated,
        }
    if isinstance(event, Approval):
        return {
            "type": "approval",
            "call_id": event.call_id,
            "decision": event.decision,
            "actor": event.actor,
        }
    if isinstance(event, ErrorEvent):
        return {"type": "error", "kind": event.kind, "message": event.message}
    raise TypeError(f"unknown event {type(event).__name__}")


def _suite(counts: SuiteCounts | None) -> dict[str, int] | None:
    return None if counts is None else {"passed": counts.passed, "failed": counts.failed}


def to_document(record: Trajectory) -> dict[str, Any]:
    identity = record.identity
    created = identity.created_at
    provenance = record.provenance
    outcomes = record.outcomes
    return {
        "schema": TRAJECTORY_SCHEMA,
        "id": record.id,
        "identity": {
            "role": identity.role,
            "model": identity.model,
            "provider": identity.provider,
            "harness_version": identity.harness_version,
            "tool_catalog_hash": identity.tool_catalog_hash,
            "seed": identity.seed,
            "task_id": identity.task_id,
            "created_at": None if created is None else created.isoformat().replace("+00:00", "Z"),
        },
        "events": [_event(event) for event in record.events],
        "outputs": {
            "final_answer": record.outputs.final_answer,
            "patches": [{"diff": patch.diff} for patch in record.outputs.patches],
            "reports": [
                {"kind": report.kind, "content": report.content}
                for report in record.outputs.reports
            ],
        },
        "outcomes": {
            "tests_before": _suite(outcomes.tests_before),
            "tests_after": _suite(outcomes.tests_after),
            "regression": outcomes.regression,
            "patch_applied": outcomes.patch_applied,
            "verifier_verdict": outcomes.verifier_verdict,
            "human_acceptance": outcomes.human_acceptance,
            "verified": outcomes.verified,
        },
        "cost": {
            "input_tokens": record.cost.input_tokens,
            "output_tokens": record.cost.output_tokens,
            "tool_calls": record.cost.tool_calls,
            "wall_seconds": record.cost.wall_seconds,
        },
        "provenance": {
            "repository": (
                None
                if provenance.repository is None
                else {"id": provenance.repository.id, "license": provenance.repository.license}
            ),
            "incident": (
                None
                if provenance.incident is None
                else {"id": provenance.incident.id, "source": provenance.incident.source}
            ),
            "producer": {"model": provenance.producer.model, "terms": provenance.producer.terms},
        },
        "redaction": {
            "applied": record.redaction.applied,
            "replacements": dict(sorted(record.redaction.replacements.items())),
        },
    }


def dumps(record: Trajectory) -> str:
    return json.dumps(
        to_document(record), sort_keys=True, separators=(",", ":"), ensure_ascii=False
    )


def write_records(path: Path, records: Iterable[Trajectory]) -> int:
    count = 0
    with path.open("w", encoding="utf-8", newline="\n") as stream:
        for record in records:
            stream.write(dumps(record))
            stream.write("\n")
            count += 1
    return count
