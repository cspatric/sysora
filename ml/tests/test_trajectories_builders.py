import hashlib
from typing import Any

from sysora_ml.trajectories.parse import parse_record
from sysora_ml.trajectories.record import DEFAULT_LIMITS, Limits, Trajectory

PATCH = (
    "diff --git a/src/parser.py b/src/parser.py\n"
    "--- a/src/parser.py\n"
    "+++ b/src/parser.py\n"
    "@@ -1,2 +1,2 @@\n"
    " def parse(text):\n"
    "-    return text.split(',')\n"
    "+    return [part.strip() for part in text.split(',')]\n"
)
CATALOG = hashlib.sha256(b"catalog").hexdigest()


def digest(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def document(
    identifier: str = "traj-1",
    *,
    repository: str | None = "repo-a",
    repository_license: str = "Apache-2.0",
    incident: str | None = "incident-1",
    source: str = "synthetic",
    model: str = "scripted-generator",
    terms: str = "operator-own",
    verified: bool = True,
    verdict: str = "accept",
    task: str = "Fix the parser so that it strips the spaces around each field.",
    patch: str | None = PATCH,
    answer: str | None = "The parser now strips each field.",
    redacted: bool = True,
    created_at: str | None = None,
    task_id: str = "task-1",
    regression: bool | None = False,
    patch_applied: bool | None = True,
    human: str = "none",
    replacements: dict[str, int] | None = None,
) -> dict[str, Any]:
    observed = "def parse(text):\n    return text.split(',')\n"
    return {
        "schema": 1,
        "id": identifier,
        "identity": {
            "role": "coder",
            "model": model,
            "provider": "local",
            "harness_version": "0.1.0",
            "tool_catalog_hash": CATALOG,
            "seed": 7,
            "task_id": task_id,
            "created_at": created_at,
        },
        "events": [
            {"type": "message", "role": "system", "content": "You fix code with small patches."},
            {"type": "message", "role": "user", "content": task},
            {
                "type": "tool_call",
                "id": "call-1",
                "name": "fs.read",
                "arguments": {"path": "src/parser.py"},
            },
            {"type": "approval", "call_id": "call-1", "decision": "approved", "actor": "policy"},
            {
                "type": "observation",
                "call_id": "call-1",
                "sha256": digest(observed),
                "bytes": len(observed),
                "excerpt": observed,
                "truncated": False,
            },
            {"type": "message", "role": "assistant", "content": "I will strip every field."},
        ],
        "outputs": {
            "final_answer": answer,
            "patches": [] if patch is None else [{"diff": patch}],
            "reports": [],
        },
        "outcomes": {
            "tests_before": {"passed": 3, "failed": 1},
            "tests_after": {"passed": 4, "failed": 0},
            "regression": regression,
            "patch_applied": patch_applied,
            "verifier_verdict": verdict,
            "human_acceptance": human,
            "verified": verified,
        },
        "cost": {"input_tokens": 900, "output_tokens": 120, "tool_calls": 1, "wall_seconds": 4.5},
        "provenance": {
            "repository": None
            if repository is None
            else {"id": repository, "license": repository_license},
            "incident": None if incident is None else {"id": incident, "source": source},
            "producer": {"model": model, "terms": terms},
        },
        "redaction": {"applied": redacted, "replacements": replacements or {}},
    }


def record(
    identifier: str = "traj-1", limits: Limits = DEFAULT_LIMITS, **changes: Any
) -> Trajectory:
    return parse_record(document(identifier, **changes), limits)


REPLACEMENTS: tuple[dict[str, int], ...] = (
    {"email": 1, "home-path": 2},
    {"email": 1, "ip-address": 1},
    {"home-path": 1},
    {"home-path": 1},
    {},
    {},
)


def dataset_documents() -> list[dict[str, Any]]:
    found: list[dict[str, Any]] = []
    for number in range(1, 7):
        first = number <= 3
        found.append(
            document(
                f"traj-{number}",
                repository="repo-a" if first else "repo-b",
                repository_license="Apache-2.0" if first else "MIT",
                incident="incident-1" if first else "incident-2",
                task=f"Fix the parser: variant {number} of the failing test.",
                task_id=f"task-{number}",
                created_at=f"2026-12-0{number}T10:00:00Z",
                replacements=REPLACEMENTS[number - 1],
            )
        )
    return found
