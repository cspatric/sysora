import importlib
from types import ModuleType
from typing import Any

Tensor = Any
NORMALIZATIONS = ("token", "sequence")
VARIANTS = ("sigmoid", "ipo")


def _torch() -> ModuleType:
    return importlib.import_module("torch")


def shift_for_causal(
    logits: Tensor, input_ids: Tensor, loss_mask: Tensor
) -> tuple[Tensor, Tensor, Tensor]:
    return logits[:, :-1], input_ids[:, 1:], loss_mask[:, 1:]


def token_nll(logits: Tensor, labels: Tensor) -> Tensor:
    logp = _torch().log_softmax(logits.float(), dim=-1)
    return -logp.gather(-1, labels.unsqueeze(-1)).squeeze(-1)


def _reduce(values: Tensor, mask: Tensor, normalization: str) -> Tensor:
    if normalization not in NORMALIZATIONS:
        raise ValueError(f"the normalization must be one of {', '.join(NORMALIZATIONS)}")
    weights = mask.to(values.dtype)
    totals = (values * weights).sum(dim=1)
    counts = weights.sum(dim=1)
    if normalization == "token":
        return totals.sum() / counts.sum()
    present = counts > 0
    return (totals[present] / counts[present]).mean()


def masked_cross_entropy(
    logits: Tensor, labels: Tensor, mask: Tensor, normalization: str = "token"
) -> Tensor:
    return _reduce(token_nll(logits, labels), mask, normalization)


def sequence_cross_entropy(logits: Tensor, labels: Tensor, mask: Tensor) -> Tensor:
    weights = mask.to(logits.dtype if logits.is_floating_point() else None)
    return (token_nll(logits, labels) * weights).sum(dim=1) / weights.sum(dim=1)


def sequence_log_probs(logits: Tensor, labels: Tensor, mask: Tensor) -> Tensor:
    nll = token_nll(logits, labels)
    return -(nll * mask.to(nll.dtype)).sum(dim=1)


def weighted_example_loss(per_example: Tensor, weights: Tensor) -> Tensor:
    return (per_example * weights).sum() / weights.sum()


def forward_kl(
    student_logits: Tensor,
    teacher_logits: Tensor,
    mask: Tensor,
    temperature: float = 1.0,
    normalization: str = "token",
) -> Tensor:
    torch = _torch()
    student = torch.log_softmax(student_logits.float() / temperature, dim=-1)
    teacher = torch.log_softmax(teacher_logits.float() / temperature, dim=-1)
    divergence = (teacher.exp() * (teacher - student)).sum(dim=-1)
    return _reduce(divergence, mask, normalization)


def distillation_loss(
    student_logits: Tensor,
    teacher_logits: Tensor,
    labels: Tensor,
    mask: Tensor,
    *,
    temperature: float,
    alpha: float,
    normalization: str = "token",
) -> tuple[Tensor, Tensor, Tensor]:
    hard = masked_cross_entropy(student_logits, labels, mask, normalization)
    soft = forward_kl(student_logits, teacher_logits, mask, temperature, normalization)
    return alpha * temperature**2 * soft + (1.0 - alpha) * hard, hard, soft


def preference_loss(
    policy_chosen: Tensor,
    policy_rejected: Tensor,
    reference_chosen: Tensor,
    reference_rejected: Tensor,
    *,
    beta: float,
    variant: str = "sigmoid",
) -> tuple[Tensor, Tensor, Tensor]:
    if variant not in VARIANTS:
        raise ValueError(f"the variant must be one of {', '.join(VARIANTS)}")
    torch = _torch()
    gap = (policy_chosen - policy_rejected) - (reference_chosen - reference_rejected)
    if variant == "sigmoid":
        per_pair = torch.nn.functional.softplus(-beta * gap)
    else:
        per_pair = (gap - 1.0 / (2.0 * beta)) ** 2
    margin = beta * ((policy_chosen - reference_chosen) - (policy_rejected - reference_rejected))
    return per_pair.mean(), margin.mean(), (margin > 0).float().mean()
