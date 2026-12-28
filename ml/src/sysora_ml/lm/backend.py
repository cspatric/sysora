import importlib.util
from collections.abc import Iterable

from .config import LmConfig

INSTALL_HINT = "uv sync --extra lm"


class BackendUnavailableError(RuntimeError):
    pass


def required_packages(config: LmConfig) -> tuple[str, ...]:
    names = ["torch", "transformers", "accelerate"]
    if config.lora is not None:
        names.append("peft")
    if config.quantization is not None:
        names.append("bitsandbytes")
    return tuple(names)


def availability(names: Iterable[str]) -> dict[str, bool]:
    return {name: importlib.util.find_spec(name) is not None for name in names}


def ensure_available(config: LmConfig) -> None:
    missing = [name for name, found in availability(required_packages(config)).items() if not found]
    if missing:
        raise BackendUnavailableError(
            f"the packages {', '.join(missing)} are not installed; "
            f"install the pinned set with: {INSTALL_HINT}"
        )
