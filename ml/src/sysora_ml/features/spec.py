import math
from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field
from typing import Any

SPEC_ID = "sysora.features"
SPEC_VERSION = 1
CLIP = 10.0
MAX_POINTS = 4096
MAX_FEATURES = 256
MAX_OUTPUT = 65_536
KINDS = ("window", "delta", "summary", "calendar")
STATISTICS = ("last", "mean", "std", "min", "max", "slope", "change")
PERIODS = ("hour", "weekday")
FIELDS = (
    "kind",
    "series",
    "labels",
    "optional",
    "window",
    "over",
    "mean",
    "std",
    "stats",
    "means",
    "stds",
    "periods",
)


class FeatureError(ValueError):
    pass


@dataclass(frozen=True)
class FeatureDef:
    kind: str
    series: str = ""
    labels: Mapping[str, str] = field(default_factory=dict)
    optional: bool = False
    window: int | None = None
    over: int | None = None
    mean: float | None = None
    std: float | None = None
    stats: Sequence[str] = ()
    means: Sequence[float] = ()
    stds: Sequence[float] = ()
    periods: Sequence[str] = ()

    @classmethod
    def from_mapping(cls, raw: Mapping[str, Any], index: int = 0) -> "FeatureDef":
        unknown = sorted(set(raw) - set(FIELDS))
        if unknown:
            raise FeatureError(f"feature {index} has unknown fields {unknown}")
        if "kind" not in raw:
            raise FeatureError(f"feature {index} has no kind")
        return cls(
            kind=raw["kind"],
            series=raw.get("series", ""),
            labels=dict(raw.get("labels", {})),
            optional=bool(raw.get("optional", False)),
            window=raw.get("window"),
            over=raw.get("over"),
            mean=raw.get("mean"),
            std=raw.get("std"),
            stats=tuple(raw.get("stats", ())),
            means=tuple(raw.get("means", ())),
            stds=tuple(raw.get("stds", ())),
            periods=tuple(raw.get("periods", ())),
        )

    def to_mapping(self) -> dict[str, Any]:
        out: dict[str, Any] = {"kind": self.kind}
        if self.series:
            out["series"] = self.series
        if self.labels:
            out["labels"] = dict(self.labels)
        if self.optional:
            out["optional"] = True
        for name in ("window", "over", "mean", "std"):
            value = getattr(self, name)
            if value is not None:
                out[name] = value
        for name in ("stats", "means", "stds", "periods"):
            value = getattr(self, name)
            if value:
                out[name] = list(value)
        return out


@dataclass(frozen=True)
class Scale:
    mean: float
    std: float


@dataclass(frozen=True)
class Shape:
    kind: str
    window: int = 0
    scale: Scale = Scale(0.0, 1.0)
    stats: Sequence[str] = ()
    scales: Sequence[Scale] = ()
    periods: Sequence[str] = ()

    @property
    def width(self) -> int:
        if self.kind in ("window", "delta"):
            return self.window
        if self.kind == "summary":
            return len(self.stats)
        return len(self.periods) * 2

    @property
    def points_needed(self) -> int:
        if self.kind == "delta":
            return self.window + 1
        if self.kind == "calendar":
            return 0
        return self.window


def _scale(index: int, mean: float | None, std: float | None) -> Scale:
    if mean is None or std is None:
        raise FeatureError(f"feature {index} needs mean and std")
    if not _finite(mean) or not _finite(std) or std <= 0:
        raise FeatureError(f"feature {index} has a mean or std that cannot normalize")
    return Scale(float(mean), float(std))


def _finite(value: float) -> bool:
    return math.isfinite(value)


def _points(index: int, count: int | None, name: str, minimum: int) -> int:
    if count is None:
        raise FeatureError(f"feature {index} needs {name}")
    if count < minimum or count > MAX_POINTS:
        raise FeatureError(f"feature {index} has {name} of {count} outside the limit")
    return count


def _forbid(index: int, kind: str, present: dict[str, bool]) -> None:
    for name, used in present.items():
        if used:
            raise FeatureError(f"feature {index} sets {name}, which kind {kind} does not use")


def compile_def(definition: FeatureDef, index: int) -> Shape:
    kind = definition.kind
    if kind not in KINDS:
        raise FeatureError(f"feature {index} has unknown kind {kind!r}")
    if kind != "calendar" and not definition.series.strip():
        raise FeatureError(f"feature {index} has an empty series name")
    if kind in ("window", "delta"):
        _forbid(
            index,
            kind,
            {
                "over": definition.over is not None,
                "stats": bool(definition.stats),
                "means": bool(definition.means),
                "stds": bool(definition.stds),
                "periods": bool(definition.periods),
            },
        )
        window = _points(index, definition.window, "window", 1)
        return Shape(kind, window=window, scale=_scale(index, definition.mean, definition.std))
    if kind == "summary":
        _forbid(
            index,
            kind,
            {
                "window": definition.window is not None,
                "mean": definition.mean is not None,
                "std": definition.std is not None,
                "periods": bool(definition.periods),
            },
        )
        over = _points(index, definition.over, "over", 2)
        stats = tuple(definition.stats)
        if not stats:
            raise FeatureError(f"feature {index} lists no statistics")
        if len(set(stats)) != len(stats) or any(name not in STATISTICS for name in stats):
            raise FeatureError(f"feature {index} has repeated or unknown statistics")
        if len(definition.means) != len(stats) or len(definition.stds) != len(stats):
            raise FeatureError(f"feature {index} needs one mean and std per statistic")
        scales = tuple(
            _scale(index, mean, std)
            for mean, std in zip(definition.means, definition.stds, strict=True)
        )
        return Shape(kind, window=over, stats=stats, scales=scales)
    _forbid(
        index,
        kind,
        {
            "series": bool(definition.series),
            "window": definition.window is not None,
            "over": definition.over is not None,
            "mean": definition.mean is not None,
            "std": definition.std is not None,
            "stats": bool(definition.stats),
            "means": bool(definition.means),
            "stds": bool(definition.stds),
            "labels": bool(definition.labels),
        },
    )
    periods = tuple(definition.periods)
    if not periods:
        raise FeatureError(f"feature {index} lists no periods")
    if len(set(periods)) != len(periods) or any(name not in PERIODS for name in periods):
        raise FeatureError(f"feature {index} has repeated or unknown periods")
    return Shape(kind, periods=periods)
