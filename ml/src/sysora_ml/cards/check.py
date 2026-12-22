from collections.abc import Iterable, Mapping, Sequence

from ..provenance import DEFAULT_ALLOWED_TERMS, NEVER_TRAINABLE_TERMS, is_permissive
from .model import TRAINING_PURPOSES, TraceCard, TrajectoryCard

PREVIEW = 5


def preview(names: Iterable[str]) -> str:
    ordered = sorted(names)
    shown = ", ".join(repr(name) for name in ordered[:PREVIEW])
    return shown if len(ordered) <= PREVIEW else f"{shown} and {len(ordered) - PREVIEW} more"


def duplicates(names: Sequence[str]) -> set[str]:
    return {name for name in names if names.count(name) > 1}


def partition_problems(
    what: str, parts: Mapping[str, Sequence[str]], members: set[str]
) -> list[str]:
    problems: list[str] = []
    owners: dict[str, list[str]] = {}
    for split, items in parts.items():
        unknown = set(items) - members
        if unknown:
            problems.append(f"split {split} names {what} that are not declared: {preview(unknown)}")
        for item in items:
            owners.setdefault(item, []).append(split)
    shared = {item: splits for item, splits in owners.items() if len(splits) > 1}
    if shared:
        listed = ", ".join(
            f"{item!r} ({', '.join(splits)})" for item, splits in sorted(shared.items())
        )
        problems.append(f"{what} in more than one split: {listed}")
    left_out = members - set(owners)
    if left_out:
        problems.append(f"{what} in no split: {preview(left_out)}")
    return problems


def _total(label: str, found: int, expected: int, against: str) -> list[str]:
    if found == expected:
        return []
    return [f"{label} add up to {found}, and {against} is {expected}"]


def check_traces(card: TraceCard) -> list[str]:
    problems: list[str] = []
    members = set(card.runs)
    if card.run_count != len(card.runs):
        problems.append(f"run_count is {card.run_count}, and runs lists {len(card.runs)}")
    recording = card.recording
    if recording.start and recording.end and recording.end < recording.start:
        problems.append("recording.to is before recording.from")
    if card.common.source != "synthetic" and not card.hosts:
        problems.append("host_class needs at least one entry unless the source is synthetic")
    names = [host.name for host in card.hosts]
    if duplicates(names):
        problems.append(f"host_class repeats a name: {preview(duplicates(names))}")
    mechanisms = [fault.mechanism for fault in card.faults]
    if duplicates(mechanisms):
        problems.append(f"fault repeats a mechanism: {preview(duplicates(mechanisms))}")
    accounted: set[str] = set()
    for fault in card.faults:
        if not fault.runs:
            problems.append(f"fault {fault.mechanism!r} lists no run")
        unknown = set(fault.runs) - members
        if unknown:
            problems.append(
                f"fault {fault.mechanism!r} names runs that are not members: {preview(unknown)}"
            )
        accounted |= set(fault.runs)
    free = set(card.fault_free_runs)
    if free - members:
        problems.append(
            f"fault_free_runs names runs that are not members: {preview(free - members)}"
        )
    if free & accounted:
        problems.append(f"runs both injected and fault free: {preview(free & accounted)}")
    unexplained = members - accounted - free
    if unexplained:
        problems.append(f"runs with neither a fault nor fault_free_runs: {preview(unexplained)}")
    parts = {split.name: split.runs for split in card.splits}
    problems.extend(partition_problems("runs", parts, members))
    return problems


def check_trajectories(card: TrajectoryCard) -> list[str]:
    problems: list[str] = []
    total = card.trajectories
    repository_ids = [entry.id for entry in card.repositories]
    incident_ids = [entry.id for entry in card.incidents]
    if duplicates(repository_ids):
        problems.append(f"repository repeats an id: {preview(duplicates(repository_ids))}")
    if duplicates(incident_ids):
        problems.append(f"incident repeats an id: {preview(duplicates(incident_ids))}")
    if not repository_ids and not incident_ids:
        problems.append(
            "a card needs at least one repository or incident, which is what splits group by"
        )
    problems.extend(
        _total(
            "generator trajectories",
            sum(g.trajectories for g in card.generators),
            total,
            "trajectories",
        )
    )
    problems.extend(
        _total(
            "split trajectories", sum(s.trajectories for s in card.splits), total, "trajectories"
        )
    )
    if sum(entry.trajectories for entry in card.repositories) > total:
        problems.append(
            f"repository trajectories add up to more than trajectories, which is {total}"
        )
    source = card.common.source
    if source != "mixed":
        stray = {entry.id for entry in card.incidents if entry.source != source}
        if stray:
            problems.append(f"incidents whose source is not {source}: {preview(stray)}")
    problems.extend(
        partition_problems(
            "repositories", {s.name: s.repositories for s in card.splits}, set(repository_ids)
        )
    )
    problems.extend(
        partition_problems(
            "incidents", {s.name: s.incidents for s in card.splits}, set(incident_ids)
        )
    )
    if card.gates.contamination and not card.gates.contamination_references:
        problems.append("gates.contamination_references must describe the lists that were checked")
    if not card.gates.contamination and card.gates.contamination_references:
        problems.append(
            "gates.contamination_references is given while gates.contamination is false"
        )
    if card.purpose in TRAINING_PURPOSES:
        problems.extend(_training_requirements(card))
    return problems


def _training_requirements(card: TrajectoryCard) -> list[str]:
    problems: list[str] = []
    for gate in ("terms", "license", "poisoning", "privacy"):
        if not getattr(card.gates, gate):
            problems.append(f"a {card.purpose} dataset must apply the {gate} gate")
    if not card.redaction.reviewed:
        problems.append("a training dataset needs redaction.reviewed to be true")
    for generator in card.generators:
        if generator.terms in NEVER_TRAINABLE_TERMS:
            problems.append(
                f"generator {generator.model!r} has the terms {generator.terms}, "
                "which never enter training"
            )
        elif generator.terms not in DEFAULT_ALLOWED_TERMS and not card.gates.allow_restricted_terms:
            problems.append(
                f"generator {generator.model!r} has the terms {generator.terms}, "
                "and gates.allow_restricted_terms is not true"
            )
    for entry in card.repositories:
        if not is_permissive(entry.license):
            problems.append(
                f"repository {entry.id!r} has the license {entry.license!r}, "
                "which is not permissive"
            )
    return problems
