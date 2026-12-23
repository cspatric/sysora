from dataclasses import dataclass

from .attempt import Attempt
from .task import Task

DEFAULT_RANKS = (1, 3)


class DiagnosisError(ValueError):
    pass


@dataclass(frozen=True)
class DiagnosisScore:
    expected_abstain: bool
    abstained: bool
    mechanism_correct: bool | None
    culprit_hits: tuple[tuple[int, bool], ...]

    @property
    def abstention_correct(self) -> bool:
        return self.abstained == self.expected_abstain


def score_diagnosis(
    task: Task, attempt: Attempt, ranks: tuple[int, ...] = DEFAULT_RANKS
) -> DiagnosisScore:
    if task.truth is None or attempt.diagnosis is None:
        raise DiagnosisError(f"{task.id} is not a diagnosis task with a diagnosis attempt")
    if any(rank < 1 for rank in ranks):
        raise DiagnosisError("a culprit rank is at least 1")
    truth, given = task.truth, attempt.diagnosis
    expected_abstain = truth.expect == "abstain"
    if expected_abstain:
        return DiagnosisScore(True, given.abstain, None, ())
    wanted = set(truth.culprits)
    named = [culprit.strip() for culprit in given.culprits]
    return DiagnosisScore(
        expected_abstain=False,
        abstained=given.abstain,
        mechanism_correct=not given.abstain and given.mechanism == truth.mechanism,
        culprit_hits=tuple((rank, bool(wanted & set(named[:rank]))) for rank in ranks),
    )
