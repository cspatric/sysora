import json
from collections.abc import Mapping
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from .errors import BenchError

SUPPORT_SCHEMA = 1
OVERHEAD_SCHEMA = 1


class InputError(BenchError):
    pass


@dataclass(frozen=True)
class FaultSupport:
    id: str
    mechanism: str | None
    supported: bool
    reason: str | None


@dataclass(frozen=True)
class Support:
    environment: str | None
    faults: tuple[FaultSupport, ...]


def _load(path: Path, name: str) -> dict[str, Any]:
    try:
        document = json.loads(path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as error:
        raise InputError(f"{name} is not valid JSON: {error}") from error
    if not isinstance(document, dict):
        raise InputError(f"{name} must hold a JSON object")
    return document


def read_support(path: Path) -> Support:
    document = _load(path, "support.json")
    if document.get("schema") != SUPPORT_SCHEMA:
        raise InputError(
            f"support.json has schema {document.get('schema')!r}, "
            f"this reader supports {SUPPORT_SCHEMA}"
        )
    raw = document.get("faults")
    if not isinstance(raw, list):
        raise InputError("support.json needs a list of faults")
    faults: list[FaultSupport] = []
    for entry in raw:
        if (
            not isinstance(entry, dict)
            or not isinstance(entry.get("id"), str)
            or not isinstance(entry.get("supported"), bool)
        ):
            raise InputError("every fault in support.json needs an id and a supported flag")
        reason = entry.get("reason")
        mechanism = entry.get("mechanism")
        if reason is not None and not isinstance(reason, str):
            raise InputError(f"the reason of fault {entry['id']!r} must be text or null")
        if mechanism is not None and not isinstance(mechanism, str):
            raise InputError(f"the mechanism of fault {entry['id']!r} must be text or null")
        faults.append(FaultSupport(entry["id"], mechanism, entry["supported"], reason))
    environment = document.get("environment")
    return Support(
        environment if isinstance(environment, str) else None,
        tuple(sorted(faults, key=lambda item: item.id)),
    )


@dataclass(frozen=True)
class Overhead:
    document: Mapping[str, Any]
    agent_version: str | None
    agent_sha256: str | None


def read_overhead(path: Path) -> Overhead:
    document = _load(path, "overhead.json")
    if document.get("schema") != OVERHEAD_SCHEMA:
        raise InputError(
            f"overhead.json has schema {document.get('schema')!r}, "
            f"this reader supports {OVERHEAD_SCHEMA}"
        )
    scenarios = document.get("scenarios")
    if not isinstance(scenarios, list) or not all(
        isinstance(item, dict) and isinstance(item.get("name"), str) for item in scenarios
    ):
        raise InputError("overhead.json needs a list of named scenarios")
    agent = document.get("agent")
    version = agent.get("version") if isinstance(agent, dict) else None
    digest = agent.get("sha256") if isinstance(agent, dict) else None
    return Overhead(
        document,
        version if isinstance(version, str) else None,
        digest if isinstance(digest, str) else None,
    )
