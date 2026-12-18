import random
from collections.abc import Mapping, Sequence

from sysora_ml.evaluation import Interruption, Series, Tick, Trace, TraceHeader

START = 1_700_000_000_000
INTERVAL_MS = 1_000


def header(interval_ms: int = INTERVAL_MS) -> TraceHeader:
    return TraceHeader(1, "0.1.0", "boot", START, interval_ms, {})


def gauge(
    metric: str = "mem.used_percent",
    identifier: int = 0,
    unit: str = "percent",
    labels: tuple[tuple[str, str], ...] = (),
) -> Series:
    return Series(identifier, metric, unit, "gauge", labels)


def counter(
    metric: str = "net.rx_bytes",
    identifier: int = 0,
    unit: str = "bytes",
    labels: tuple[tuple[str, str], ...] = (),
) -> Series:
    return Series(identifier, metric, unit, "counter", labels)


def build(
    columns: Mapping[Series, Sequence[float | None]],
    interval_ms: int = INTERVAL_MS,
    interruptions: Mapping[int, tuple[Interruption, ...]] | None = None,
) -> Trace:
    length = max(len(values) for values in columns.values())
    ticks = []
    for index in range(length):
        values: dict[Series, float] = {}
        for series, column in columns.items():
            value = column[index] if index < len(column) else None
            if value is not None:
                values[series] = float(value)
        ticks.append(
            Tick(START + index * interval_ms, values, (interruptions or {}).get(index, ()))
        )
    return Trace(header(interval_ms), tuple(ticks), False)


def steady(length: int, level: float = 40.0, wobble: float = 0.1) -> list[float]:
    return [level + (index % 3) * wobble for index in range(length)]


def noisy(
    generator: random.Random, length: int, level: float = 40.0, sigma: float = 1.0
) -> list[float]:
    return [generator.gauss(level, sigma) for _ in range(length)]


def random_trace(seed: int, length: int = 260) -> Trace:
    generator = random.Random(seed)
    columns: dict[Series, list[float | None]] = {}
    interruptions: dict[int, tuple[Interruption, ...]] = {}
    memory = noisy(generator, length, 40.0, 0.5)
    shift = generator.randint(120, 200)
    for index in range(shift, min(shift + generator.randint(4, 30), length)):
        memory[index] += generator.choice((-1, 1)) * generator.uniform(5.0, 40.0)
    columns[gauge("mem.used_percent", 0)] = list(memory)
    cpu: list[float | None] = list(noisy(generator, length, 20.0, 3.0))
    for index in range(length):
        if generator.random() < 0.05:
            cpu[index] = None
    columns[gauge("cpu.usage_percent", 1)] = cpu
    columns[gauge("load.avg1", 2, "ratio")] = [0.5] * length
    columns[gauge("host.uptime_seconds", 3, "seconds")] = [float(index) for index in range(length)]
    rx = counter("net.rx_bytes", 4)
    total = 0.0
    counted: list[float | None] = []
    reset_at = generator.randint(60, 200)
    for index in range(length):
        total += generator.uniform(900.0, 1_100.0) * (30 if index > reset_at + 40 else 1)
        if index == reset_at:
            total = 0.0
            interruptions[index] = (Interruption("net.rx_bytes", (), "counter reset"),)
        counted.append(total)
    columns[rx] = counted
    columns[counter("disk.read_bytes", 5, "bytes", (("device", "sda"),))] = [
        float(index * 4096) for index in range(length)
    ]
    return build(columns, interruptions=interruptions)
