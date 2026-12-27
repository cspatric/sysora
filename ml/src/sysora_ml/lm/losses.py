import math
from dataclasses import dataclass

import numpy as np
from numpy.typing import NDArray

Floats = NDArray[np.float64]

NORMALIZATIONS = ("token", "sequence")
PREFERENCE_VARIANTS = ("sigmoid", "ipo")
MINIMUM_POSITIONS = 2


class LossError(ValueError):
    pass


@dataclass(frozen=True)
class PreferenceResult:
    loss: float
    reward_margin: float
    accuracy: float
    chosen_reward: float
    rejected_reward: float
    per_pair: tuple[float, ...]


@dataclass(frozen=True)
class DistillationResult:
    loss: float
    hard: float
    soft: float


def _floats(name: str, value: object, dimensions: int) -> Floats:
    array = np.asarray(value, dtype=np.float64)
    if array.ndim != dimensions:
        raise LossError(f"{name} must have {dimensions} dimensions, it has {array.ndim}")
    if array.size == 0:
        raise LossError(f"{name} must not be empty")
    if not np.all(np.isfinite(array)):
        raise LossError(f"{name} must be finite")
    return array


def _labels(labels: object, vocabulary: int) -> NDArray[np.int64]:
    array = np.asarray(labels)
    if array.dtype.kind not in "iu":
        raise LossError("labels must be integers")
    found = array.astype(np.int64)
    if found.size and (np.min(found) < 0 or np.max(found) >= vocabulary):
        raise LossError(f"labels must be from 0 to {vocabulary - 1}")
    return found


def _weights(mask: object) -> Floats:
    array = np.asarray(mask)
    if array.dtype != np.bool_ and not np.all(np.isin(array, (0, 1))):
        raise LossError("the mask must hold only 0 and 1")
    weights = array.astype(np.float64)
    if weights.sum() <= 0:
        raise LossError("the mask selects no token")
    return weights


def _aligned(
    logits: object, labels: object, mask: object
) -> tuple[Floats, NDArray[np.int64], Floats]:
    scores = _floats("logits", logits, 3)
    found = _labels(labels, scores.shape[-1])
    weights = _weights(mask)
    if found.shape != scores.shape[:2] or weights.shape != scores.shape[:2]:
        raise LossError("labels and mask must have the shape of the logits without the vocabulary")
    return scores, found, weights


def log_softmax(logits: object, temperature: float = 1.0) -> Floats:
    if not temperature > 0 or not math.isfinite(temperature):
        raise LossError("the temperature must be above 0")
    scaled = _floats("logits", logits, 3) / temperature
    shifted = scaled - scaled.max(axis=-1, keepdims=True)
    normaliser = np.log(np.exp(shifted).sum(axis=-1, keepdims=True))
    return np.asarray(shifted - normaliser, dtype=np.float64)


def shift_for_causal(
    logits: object, input_ids: object, loss_mask: object
) -> tuple[Floats, NDArray[np.int64], Floats]:
    scores = _floats("logits", logits, 3)
    identifiers = np.asarray(input_ids)
    flags = np.asarray(loss_mask)
    if scores.shape[1] < MINIMUM_POSITIONS:
        raise LossError("a causal shift needs at least two positions")
    if identifiers.shape != scores.shape[:2] or flags.shape != scores.shape[:2]:
        raise LossError("input_ids and loss_mask must have the shape of the logits")
    return scores[:, :-1], _labels(identifiers[:, 1:], scores.shape[-1]), flags[:, 1:].astype(float)


def token_nll(logits: object, labels: object) -> Floats:
    scores = _floats("logits", logits, 3)
    found = _labels(labels, scores.shape[-1])
    if found.shape != scores.shape[:2]:
        raise LossError("labels must have the shape of the logits without the vocabulary")
    picked = np.take_along_axis(log_softmax(scores), found[..., None], axis=-1)[..., 0]
    return -picked


def _reduce(values: Floats, weights: Floats, normalization: str) -> float:
    if normalization not in NORMALIZATIONS:
        raise LossError(f"the normalization must be one of {', '.join(NORMALIZATIONS)}")
    totals = (values * weights).sum(axis=1)
    counts = weights.sum(axis=1)
    if normalization == "token":
        return float(totals.sum() / counts.sum())
    present = counts > 0
    return float((totals[present] / counts[present]).mean())


def masked_cross_entropy(
    logits: object, labels: object, mask: object, normalization: str = "token"
) -> float:
    scores, found, weights = _aligned(logits, labels, mask)
    return _reduce(token_nll(scores, found), weights, normalization)


def sequence_cross_entropy(logits: object, labels: object, mask: object) -> Floats:
    scores, found, weights = _aligned(logits, labels, mask)
    counts = weights.sum(axis=1)
    if np.any(counts == 0):
        raise LossError("every sequence needs at least one trained token")
    return np.asarray((token_nll(scores, found) * weights).sum(axis=1) / counts)


def sequence_log_probs(logits: object, labels: object, mask: object) -> Floats:
    scores, found, weights = _aligned(logits, labels, mask)
    return np.asarray(-(token_nll(scores, found) * weights).sum(axis=1))


def forward_kl(
    student_logits: object,
    teacher_logits: object,
    mask: object,
    temperature: float = 1.0,
    normalization: str = "token",
) -> float:
    student = log_softmax(student_logits, temperature)
    teacher = log_softmax(teacher_logits, temperature)
    if student.shape != teacher.shape:
        raise LossError("the student and teacher logits must have the same shape")
    weights = _weights(mask)
    if weights.shape != student.shape[:2]:
        raise LossError("the mask must have the shape of the logits without the vocabulary")
    divergence = (np.exp(teacher) * (teacher - student)).sum(axis=-1)
    return _reduce(divergence, weights, normalization)


def distillation_loss(
    student_logits: object,
    teacher_logits: object,
    labels: object,
    mask: object,
    *,
    temperature: float,
    alpha: float,
    normalization: str = "token",
) -> DistillationResult:
    if not 0.0 <= alpha <= 1.0:
        raise LossError("alpha must be from 0 to 1")
    hard = masked_cross_entropy(student_logits, labels, mask, normalization)
    soft = forward_kl(student_logits, teacher_logits, mask, temperature, normalization)
    return DistillationResult(alpha * temperature**2 * soft + (1.0 - alpha) * hard, hard, soft)


def weighted_example_loss(per_example: object, weights: object) -> float:
    losses = _floats("per_example", per_example, 1)
    scale = _floats("weights", weights, 1)
    if losses.shape != scale.shape:
        raise LossError("per_example and weights must have the same length")
    if np.any(scale < 0) or scale.sum() <= 0:
        raise LossError("the weights must not be negative and must not all be zero")
    return float((losses * scale).sum() / scale.sum())


def _stable_softplus(values: Floats) -> Floats:
    return np.asarray(np.logaddexp(0.0, values))


def preference_loss(
    policy_chosen: object,
    policy_rejected: object,
    reference_chosen: object,
    reference_rejected: object,
    *,
    beta: float,
    variant: str = "sigmoid",
) -> PreferenceResult:
    if variant not in PREFERENCE_VARIANTS:
        raise LossError(f"the variant must be one of {', '.join(PREFERENCE_VARIANTS)}")
    if not beta > 0 or not math.isfinite(beta):
        raise LossError("beta must be above 0")
    chosen = _floats("policy_chosen", policy_chosen, 1)
    rejected = _floats("policy_rejected", policy_rejected, 1)
    chosen_reference = _floats("reference_chosen", reference_chosen, 1)
    rejected_reference = _floats("reference_rejected", reference_rejected, 1)
    if not chosen.shape == rejected.shape == chosen_reference.shape == rejected_reference.shape:
        raise LossError("the four log-probability arrays must have the same length")
    gap = (chosen - rejected) - (chosen_reference - rejected_reference)
    if variant == "sigmoid":
        per_pair = _stable_softplus(-beta * gap)
    else:
        per_pair = (gap - 1.0 / (2.0 * beta)) ** 2
    chosen_reward = beta * (chosen - chosen_reference)
    rejected_reward = beta * (rejected - rejected_reference)
    margin = chosen_reward - rejected_reward
    return PreferenceResult(
        loss=float(per_pair.mean()),
        reward_margin=float(margin.mean()),
        accuracy=float((margin > 0).mean()),
        chosen_reward=float(chosen_reward.mean()),
        rejected_reward=float(rejected_reward.mean()),
        per_pair=tuple(float(value) for value in per_pair),
    )


def perplexity(logits: object, labels: object, mask: object) -> float:
    mean = masked_cross_entropy(logits, labels, mask, "token")
    try:
        return math.exp(mean)
    except OverflowError:
        return math.inf


def token_accuracy(logits: object, labels: object, mask: object) -> float:
    scores, found, weights = _aligned(logits, labels, mask)
    correct = (scores.argmax(axis=-1) == found).astype(np.float64)
    return float((correct * weights).sum() / weights.sum())
