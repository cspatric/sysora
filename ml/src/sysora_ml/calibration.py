import bisect
import json
import math
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from typing import Any

MAX_POINTS = 1025
MIN_SAMPLES = 20
MIN_POINTS = 2


class CalibrationError(ValueError):
    pass


@dataclass(frozen=True)
class Calibration:
    kind: str
    center: float = 0.0
    scale: float = 1.0
    points: Sequence[float] = ()

    def validate(self) -> None:
        if self.kind == "identity":
            return
        if self.kind == "logistic":
            if not (math.isfinite(self.center) and math.isfinite(self.scale) and self.scale > 0):
                raise CalibrationError("logistic needs a finite center and a positive scale")
            return
        if self.kind == "percentile":
            if not MIN_POINTS <= len(self.points) <= MAX_POINTS or not all(
                math.isfinite(point) for point in self.points
            ):
                raise CalibrationError("a percentile table needs 2 to 1025 finite points")
            if any(
                later < earlier
                for earlier, later in zip(self.points, self.points[1:], strict=False)
            ):
                raise CalibrationError("the percentile points must not decrease")
            return
        raise CalibrationError(f"unknown calibration kind {self.kind!r}")

    def apply(self, raw: float) -> float:
        self.validate()
        if self.kind == "identity":
            return min(1.0, max(0.0, raw))
        if self.kind == "logistic":
            return 1.0 / (1.0 + math.exp(-(raw - self.center) / self.scale))
        points = self.points
        if raw <= points[0]:
            return 0.0
        if raw >= points[-1]:
            return 1.0
        upper = bisect.bisect_right(points, raw)
        lower = upper - 1
        fraction = (raw - points[lower]) / (points[upper] - points[lower])
        return (lower + fraction) / (len(points) - 1)

    def to_mapping(self) -> dict[str, Any]:
        self.validate()
        if self.kind == "identity":
            return {"kind": "identity"}
        if self.kind == "logistic":
            return {"kind": "logistic", "center": self.center, "scale": self.scale}
        return {"kind": "percentile", "points": list(self.points)}

    @classmethod
    def from_mapping(cls, raw: Mapping[str, Any]) -> "Calibration":
        kind = raw.get("kind")
        allowed = {
            "identity": {"kind"},
            "logistic": {"kind", "center", "scale"},
            "percentile": {"kind", "points"},
        }
        if kind not in allowed or set(raw) - allowed[kind]:
            raise CalibrationError("unknown calibration kind or field")
        result = cls(
            kind,
            center=float(raw.get("center", 0.0)),
            scale=float(raw.get("scale", 1.0)),
            points=tuple(float(point) for point in raw.get("points", ())),
        )
        result.validate()
        return result


def fit_percentile(scores: Sequence[float], points: int = 101) -> Calibration:
    if not MIN_POINTS <= points <= MAX_POINTS:
        raise CalibrationError("the table needs 2 to 1025 points")
    finite = sorted(score for score in scores if math.isfinite(score))
    if len(finite) < MIN_SAMPLES:
        raise CalibrationError(
            f"{len(finite)} finite scores are too few to calibrate, at least {MIN_SAMPLES} needed"
        )
    table = []
    for index in range(points):
        position = index / (points - 1) * (len(finite) - 1)
        lower = math.floor(position)
        upper = min(lower + 1, len(finite) - 1)
        table.append(finite[lower] + (position - lower) * (finite[upper] - finite[lower]))
    result = Calibration("percentile", points=tuple(table))
    result.validate()
    return result


def baseline_json(calibration: Calibration) -> str:
    return json.dumps(calibration.to_mapping(), indent=1, sort_keys=True, allow_nan=False) + "\n"
