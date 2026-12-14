import unittest
from collections.abc import Mapping, Sequence

from sysora_ml.evaluation import Interruption, RobustZ, Series, Tick, Trace, TraceHeader, detect
from sysora_ml.evaluation.baselines import domain_of

INTERVAL_MS = 10_000
START = 1_700_000_000_000


def header() -> TraceHeader:
    return TraceHeader(1, "0.1.0", "boot", START, INTERVAL_MS, {})


def series(
    metric: str = "mem.used_percent",
    unit: str = "percent",
    kind: str = "gauge",
    labels: tuple[tuple[str, str], ...] = (),
    identifier: int = 0,
) -> Series:
    return Series(identifier, metric, unit, kind, labels)


def trace_of(
    subject: Series,
    values: Sequence[float],
    interruptions: Mapping[int, tuple[Interruption, ...]] | None = None,
) -> Trace:
    ticks = tuple(
        Tick(
            START + index * INTERVAL_MS,
            {subject: value},
            (interruptions or {}).get(index, ()),
        )
        for index, value in enumerate(values)
    )
    return Trace(header(), ticks, False)


def steady(length: int, level: float = 40.0) -> list[float]:
    return [level + (index % 3) * 0.1 for index in range(length)]


class RobustZTests(unittest.TestCase):
    def test_a_steady_series_raises_nothing(self) -> None:
        result = detect(trace_of(series(), steady(400)))
        self.assertEqual(result.alerts, ())
        self.assertEqual((result.series, result.evaluated, result.insufficient), (1, 1, 0))

    def test_a_sustained_jump_raises_one_alert_after_the_persistence(self) -> None:
        values = steady(100) + [70.0] * 20
        result = detect(trace_of(series(), values))
        (alert,) = result.alerts
        self.assertEqual(alert.at, START + 102 * INTERVAL_MS)
        self.assertEqual(alert.domain, "memory")
        self.assertEqual(alert.metric, "mem.used_percent")
        self.assertEqual(alert.rule, "baseline.robust_z")

    def test_a_single_spike_is_not_enough(self) -> None:
        values = [*steady(100), 70.0, *steady(50)]
        self.assertEqual(detect(trace_of(series(), values)).alerts, ())

    def test_a_second_episode_after_recovery_raises_again(self) -> None:
        values = steady(100) + [70.0] * 5 + steady(30) + [70.0] * 5
        self.assertEqual(len(detect(trace_of(series(), values)).alerts), 2)

    def test_a_deviation_below_the_unit_floor_is_not_an_anomaly(self) -> None:
        values = steady(100) + [45.0] * 20
        self.assertEqual(detect(trace_of(series(), values)).alerts, ())

    def test_a_series_without_enough_history_is_not_judged(self) -> None:
        values = steady(30) + [90.0] * 10
        result = detect(trace_of(series(), values))
        self.assertEqual(result.alerts, ())
        self.assertEqual((result.evaluated, result.insufficient), (0, 1))

    def test_a_drop_is_an_anomaly_as_well(self) -> None:
        values = steady(100) + [5.0] * 10
        self.assertEqual(len(detect(trace_of(series(), values)).alerts), 1)

    def test_excluded_series_are_not_measured(self) -> None:
        uptime = series("host.uptime_seconds", "seconds")
        result = detect(trace_of(uptime, [float(index * 10) for index in range(300)]))
        self.assertEqual((result.alerts, result.excluded, result.series), ((), 1, 0))
        config = RobustZ(exclude_prefixes=("mem.",))
        self.assertEqual(detect(trace_of(series(), steady(10) + [99.0] * 90), config).alerts, ())

    def test_a_counter_is_judged_by_its_rate(self) -> None:
        counter = series("net.rx_bytes_total", "bytes", "counter")
        flat = [float(index * 1_000) for index in range(100)]
        burst = [flat[-1] + (index + 1) * 50_000_000 for index in range(15)]
        result = detect(trace_of(counter, flat + burst))
        (alert,) = result.alerts
        self.assertEqual(alert.domain, "network")

    def test_a_counter_reset_is_not_a_burst(self) -> None:
        counter = series("net.rx_bytes_total", "bytes", "counter")
        before = [float(index * 1_000) for index in range(100)]
        after = [float(index * 1_000) for index in range(30)]
        reset = {100: (Interruption("net.rx_bytes_total", (), "counter_reset"),)}
        self.assertEqual(detect(trace_of(counter, before + after, reset)).alerts, ())

    def test_a_counter_that_goes_backwards_is_skipped(self) -> None:
        counter = series("vm.oom_kills_total", "count", "counter")
        values = (
            [float(index) for index in range(100)]
            + [3.0]
            + [float(100 + index) for index in range(20)]
        )
        self.assertEqual(detect(trace_of(counter, values)).alerts, ())

    def test_a_flat_series_with_a_small_relative_change_stays_quiet(self) -> None:
        total = series("mem.total_bytes", "bytes")
        values = [16_000_000_000.0] * 100 + [16_000_100_000.0] * 20
        self.assertEqual(detect(trace_of(total, values)).alerts, ())

    def test_parameters_are_validated(self) -> None:
        with self.assertRaises(ValueError):
            RobustZ(window=10, min_history=60)
        with self.assertRaises(ValueError):
            RobustZ(threshold=0)
        with self.assertRaises(ValueError):
            RobustZ(persistence=0)

    def test_the_result_is_deterministic(self) -> None:
        values = steady(100) + [70.0] * 20
        first = detect(trace_of(series(), values))
        second = detect(trace_of(series(), values))
        self.assertEqual(first, second)


class DomainTests(unittest.TestCase):
    def test_domains_follow_the_metric_name(self) -> None:
        cases = {
            "mem.used_percent": "memory",
            "swap.used_percent": "memory",
            "cpu.iowait_percent": "cpu",
            "load.1m": "cpu",
            "fs.used_percent": "storage",
            "disk.busy_percent": "storage",
            "net.rx_errors_per_second": "network",
            "kernel.tasks_percent": "kernel",
            "cgroup.pids_current": "container",
            "agent.tick_duration_seconds": "agent",
            "host.uptime_seconds": "other",
        }
        for metric, domain in cases.items():
            self.assertEqual(domain_of(series(metric)), domain, metric)

    def test_pressure_follows_its_resource(self) -> None:
        for resource, domain in {"cpu": "cpu", "memory": "memory", "io": "storage"}.items():
            subject = series("pressure.some_avg10", labels=(("resource", resource),))
            self.assertEqual(domain_of(subject), domain)
        self.assertEqual(domain_of(series("pressure.some_avg10")), "other")
