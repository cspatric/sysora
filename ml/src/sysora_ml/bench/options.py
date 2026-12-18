from dataclasses import dataclass, field
from pathlib import Path

from ..evaluation.metrics import DEFAULT_RESAMPLES
from ..evaluation.operating import DEFAULT_TARGETS
from ..evaluation.protocol import DEFAULT_FAMILY, DEFAULT_PERMUTATIONS, Family
from .replay import DEFAULT_TIMEOUT


@dataclass(frozen=True)
class Options:
    seed: int = 0
    resamples: int = DEFAULT_RESAMPLES
    permutations: int = DEFAULT_PERMUTATIONS
    exclude_unreliable: bool = False
    robustness: bool = False
    timing: bool = False
    sysora: Path | None = None
    overhead: Path | None = None
    support: Path | None = None
    timeout: float = DEFAULT_TIMEOUT
    recalls: tuple[float, ...] = DEFAULT_TARGETS
    family: Family = field(default=DEFAULT_FAMILY)
