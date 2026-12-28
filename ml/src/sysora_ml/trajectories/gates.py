from collections.abc import Iterable, Sequence
from dataclasses import dataclass

from ..provenance import (
    DEFAULT_ALLOWED_TERMS,
    NEVER_TRAINABLE_TERMS,
    PERMISSIVE_LICENSES,
    is_permissive,
)
from .contamination import ReferenceIndex
from .record import CONCLUSIVE_VERDICTS, Trajectory

PURPOSES = ("sft", "preference", "analysis")
TERMS_GATE = "terms"
LICENSE_GATE = "license"
POISONING_GATE = "poisoning"
PRIVACY_GATE = "privacy"
CONTAMINATION_GATE = "contamination"


@dataclass(frozen=True)
class GatePolicy:
    allowed_terms: frozenset[str] = DEFAULT_ALLOWED_TERMS
    allowed_licenses: frozenset[str] = PERMISSIVE_LICENSES

    def __post_init__(self) -> None:
        forbidden = self.allowed_terms & NEVER_TRAINABLE_TERMS
        if forbidden:
            raise ValueError(f"these terms can never be allowed: {', '.join(sorted(forbidden))}")


@dataclass(frozen=True)
class Rejection:
    gate: str
    reason: str


@dataclass(frozen=True)
class RejectedRecord:
    id: str
    rejections: tuple[Rejection, ...]


@dataclass(frozen=True)
class GateResult:
    accepted: tuple[Trajectory, ...]
    rejected: tuple[RejectedRecord, ...]


def terms_gate(record: Trajectory, policy: GatePolicy) -> Rejection | None:
    producer = record.provenance.producer
    if producer.terms in policy.allowed_terms:
        return None
    return Rejection(
        TERMS_GATE,
        f"the model {producer.model!r} has the terms {producer.terms}, which do not allow training",
    )


def license_gate(record: Trajectory, policy: GatePolicy) -> Rejection | None:
    repository = record.provenance.repository
    if repository is None or is_permissive(repository.license, policy.allowed_licenses):
        return None
    return Rejection(
        LICENSE_GATE,
        f"the repository {repository.id!r} has the license {repository.license!r}, "
        "which is neither permissive nor operator-owned",
    )


def poisoning_gate(record: Trajectory, purpose: str) -> Rejection | None:
    outcomes = record.outcomes
    if not outcomes.verified:
        return Rejection(
            POISONING_GATE, "the outcome is not verified, so it is kept for analysis only"
        )
    usable = CONCLUSIVE_VERDICTS if purpose == "preference" else ("accept",)
    if outcomes.verifier_verdict not in usable:
        return Rejection(POISONING_GATE, f"the verified verdict is {outcomes.verifier_verdict}")
    if purpose == "preference":
        return None
    if outcomes.regression is True:
        return Rejection(POISONING_GATE, "the patch caused a regression")
    if outcomes.human_acceptance == "rejected":
        return Rejection(POISONING_GATE, "a person rejected the outcome")
    return None


def privacy_gate(record: Trajectory) -> Rejection | None:
    if record.redaction.applied:
        return None
    return Rejection(PRIVACY_GATE, "the trajectory has not been through redaction")


def contamination_gate(record: Trajectory, index: ReferenceIndex) -> Rejection | None:
    candidates = [("task", record.task_text), *[("patch", text) for text in record.patch_texts]]
    for source, text in candidates:
        found = index.match(text) if text else None
        if found is not None:
            return Rejection(
                CONTAMINATION_GATE,
                f"the {source} matches the held-out item {found.reference!r}: {found.how}, "
                f"overlap {found.overlap:.2f}",
            )
    return None


def check_record(
    record: Trajectory,
    purpose: str,
    policy: GatePolicy,
    index: ReferenceIndex | None = None,
) -> tuple[Rejection, ...]:
    if purpose not in PURPOSES:
        raise ValueError(f"the purpose must be one of {', '.join(PURPOSES)}")
    checks: list[Rejection | None] = [privacy_gate(record)]
    if purpose != "analysis":
        checks += [
            terms_gate(record, policy),
            license_gate(record, policy),
            poisoning_gate(record, purpose),
        ]
        if index is not None:
            checks.append(contamination_gate(record, index))
    return tuple(check for check in checks if check is not None)


def apply_gates(
    records: Iterable[Trajectory],
    purpose: str,
    policy: GatePolicy | None = None,
    index: ReferenceIndex | None = None,
) -> GateResult:
    chosen = GatePolicy() if policy is None else policy
    accepted: list[Trajectory] = []
    rejected: list[RejectedRecord] = []
    for record in records:
        found = check_record(record, purpose, chosen, index)
        if found:
            rejected.append(RejectedRecord(record.id, found))
        else:
            accepted.append(record)
    return GateResult(tuple(accepted), tuple(rejected))


def rejection_counts(rejected: Sequence[RejectedRecord]) -> dict[str, int]:
    counts: dict[str, int] = {}
    for item in rejected:
        for gate in sorted({rejection.gate for rejection in item.rejections}):
            counts[gate] = counts.get(gate, 0) + 1
    return counts
