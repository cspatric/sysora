from collections.abc import Mapping
from typing import Any

from ..evaluation.metrics import Estimate

Document = dict[str, Any]


def estimate_json(value: Estimate) -> Document:
    interval = None
    if value.interval is not None:
        interval = {
            "low": value.interval.low,
            "high": value.interval.high,
            "level": value.interval.level,
            "resamples": value.interval.resamples,
        }
    return {"value": value.value, "interval": interval, "reason": value.reason}


def unavailable(reason: str) -> Document:
    return {"value": None, "interval": None, "reason": reason}


def cell(value: Mapping[str, Any] | None, digits: int = 3, unit: str = "") -> str:
    if value is None:
        return "-"
    if value.get("value") is None:
        return f"unavailable ({value.get('reason')})"
    text = f"{value['value']:.{digits}f}{unit}"
    interval = value.get("interval")
    if interval:
        level = round(interval["level"] * 100)
        low = f"{interval['low']:.{digits}f}{unit}"
        high = f"{interval['high']:.{digits}f}{unit}"
        return f"{text} [{low}, {high}] at {level}%"
    return f"{text} (no interval: {value.get('reason')})"


def plain(value: float | None, digits: int = 3, unit: str = "") -> str:
    return "-" if value is None else f"{value:.{digits}f}{unit}"
