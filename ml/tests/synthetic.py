import json
import random
from pathlib import Path

START = 1_700_000_000_000
RAMP = 40
HOLD = 10
SPACING = 120
LEVEL = 90.0

HEADER = {
    "trace": "header",
    "schema": 1,
    "version": "0.1.0",
    "boot_id": "synthetic",
    "started_at": START,
    "resource": {},
}
SERIES: tuple[tuple[int, str, str, dict[str, str]], ...] = (
    (0, "mem.used_percent", "percent", {}),
    (1, "pressure.some_avg10", "percent", {"resource": "memory"}),
    (2, "cpu.usage_percent", "percent", {}),
)


def episode_starts(generator: random.Random, ticks: int, episodes: int) -> list[int]:
    starts: list[int] = []
    cursor = 60
    for _ in range(episodes):
        cursor += generator.randint(SPACING, SPACING + 60)
        if cursor + RAMP + HOLD + 30 >= ticks:
            break
        starts.append(cursor)
        cursor += RAMP + HOLD
    return starts


def progress(tick: int, starts: list[int]) -> float:
    for start in starts:
        if start <= tick < start + RAMP:
            return (tick - start) / RAMP
        if start + RAMP <= tick < start + RAMP + HOLD:
            return 1.0
    return 0.0


def write_run(
    root: Path,
    name: str,
    *,
    seed: int,
    ticks: int = 900,
    episodes: int = 3,
    interval_ms: int = 1_000,
    timeline: bool = True,
) -> Path:
    generator = random.Random(seed)
    starts = episode_starts(generator, ticks, episodes)
    directory = root / name
    directory.mkdir(parents=True)
    lines = [json.dumps({**HEADER, "interval_ms": interval_ms})]
    for identifier, metric, unit, labels in SERIES:
        lines.append(
            json.dumps(
                {
                    "trace": "series",
                    "id": identifier,
                    "metric": metric,
                    "unit": unit,
                    "kind": "gauge",
                    "labels": labels,
                }
            )
        )
    for tick in range(ticks):
        rise = progress(tick, starts)
        lagged = progress(tick - 5, starts)
        used = 50.0 + 46.0 * rise + generator.gauss(0.0, 1.0)
        pressure = max(0.0, 10.0 * lagged + generator.gauss(0.0, 0.3))
        cpu = 20.0 + generator.gauss(0.0, 5.0)
        lines.append(
            json.dumps(
                {
                    "trace": "tick",
                    "at": START + tick * interval_ms,
                    "values": [[0, used], [1, pressure], [2, cpu]],
                }
            )
        )
    (directory / "trace.jsonl").write_text("\n".join(lines) + "\n", encoding="utf-8")
    if timeline:
        parts = ["schema = 1", "", "[tolerance]", "before_seconds = 10", "after_seconds = 20"]
        for index, start in enumerate(starts):
            onset = START + start * interval_ms
            end = START + (start + RAMP + HOLD) * interval_ms
            parts += [
                "",
                "[[fault]]",
                f'id = "ramp-{index}"',
                'mechanism = "synthetic_ramp"',
                f"onset = {onset}",
                f"end = {end}",
                'domains = ["memory"]',
            ]
        (directory / "timeline.toml").write_text("\n".join(parts) + "\n", encoding="utf-8")
    return directory
