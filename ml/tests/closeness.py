import math
from collections.abc import Iterable
from typing import Any

RELATIVE = 1e-9
ABSOLUTE = 1e-12


def difference(left: Any, right: Any, path: str = "$") -> str | None:
    if isinstance(left, dict) and isinstance(right, dict):
        return _mappings(left, right, path)
    if isinstance(left, list) and isinstance(right, list):
        return _sequences(left, right, path)
    if isinstance(left, float) and isinstance(right, float):
        if math.isclose(left, right, rel_tol=RELATIVE, abs_tol=ABSOLUTE):
            return None
        return f"{path}: {left!r} is not close to {right!r}"
    if type(left) is not type(right) or left != right:
        return f"{path}: {left!r} differs from {right!r}"
    return None


def _mappings(left: dict[str, Any], right: dict[str, Any], path: str) -> str | None:
    if left.keys() != right.keys():
        return f"{path}: the keys differ"
    return _first(difference(left[key], right[key], f"{path}.{key}") for key in left)


def _sequences(left: list[Any], right: list[Any], path: str) -> str | None:
    if len(left) != len(right):
        return f"{path}: lengths {len(left)} and {len(right)}"
    return _first(
        difference(first, second, f"{path}[{index}]")
        for index, (first, second) in enumerate(zip(left, right, strict=True))
    )


def _first(found: Iterable[str | None]) -> str | None:
    return next((item for item in found if item is not None), None)
