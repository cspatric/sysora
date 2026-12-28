import math
import random
import unittest
from typing import Any

import numpy as np

from sysora_ml.evaluation import RobustZ, detect
from sysora_ml.evaluation.seasonal import (
    SeasonalConfig,
    build_grid,
    causal_residuals,
    periods_in_readings,
    phase_medians,
    robust_spread,
    seasonal_decomposition,
    seasonal_profile,
    seasonal_table,
)
from tracekit import START, build, counter, gauge, steady

PERIOD = 100
CONFIG = SeasonalConfig(periods_seconds=(PERIOD,))


def seconds_of(at: int) -> int:
    return (at - START) // 1_000


def wave(length: int, seed: int = 5, noise: float = 0.2) -> list[float]:
    generator = random.Random(seed)
    return [
        50 + 10 * math.sin(2 * math.pi * index / PERIOD) + generator.gauss(0, noise)
        for index in range(length)
    ]


def missing_trough(length: int = 500) -> list[float]:
    values = wave(length)
    for index in range(365, 386):
        values[index] = 50.0
    return values


class PrimitiveTests(unittest.TestCase):
    def test_the_phase_median_ignores_missing_cells(self) -> None:
        grid = np.array([[1.0, np.nan, 5.0], [3.0, np.nan, 7.0], [2.0, np.nan, np.nan]])
        medians = phase_medians(grid)
        self.assertEqual(medians[0], 2.0)
        self.assertTrue(np.isnan(medians[1]))
        self.assertEqual(medians[2], 6.0)

    def test_the_profile_survives_one_corrupt_cycle(self) -> None:
        values = [math.sin(2 * math.pi * index / 20) for index in range(60)]
        values[30] += 50.0
        ticks = np.arange(60, dtype=np.int64)
        grid, start = build_grid(ticks, np.array(values), 20, 3)
        profile = seasonal_profile(grid, start, 20)
        self.assertAlmostEqual(float(profile[10]), math.sin(2 * math.pi * 10 / 20), places=6)
        self.assertAlmostEqual(float(profile[5]), math.sin(2 * math.pi * 5 / 20), places=6)

    def test_the_profile_is_indexed_by_the_phase_of_the_tick(self) -> None:
        values = [float(index % 5) for index in range(40)]
        ticks = np.arange(3, 43, dtype=np.int64)
        grid, start = build_grid(ticks, np.array(values), 5, 8)
        profile = seasonal_profile(grid, start, 5)
        for tick, value in zip(ticks[:5], values[:5], strict=True):
            self.assertAlmostEqual(float(profile[tick % 5]) + 2.0, value)

    def test_a_decomposition_leaves_little_residual_on_a_clean_wave(self) -> None:
        values = [math.sin(2 * math.pi * index / 24) for index in range(96)]
        profile, residual = seasonal_decomposition(values, 24, 5)
        self.assertEqual(len(profile), 24)
        self.assertLess(float(np.max(np.abs(residual))), 1e-9)

    def test_a_decomposition_needs_two_periods(self) -> None:
        with self.assertRaises(ValueError):
            seasonal_decomposition([1.0] * 30, 20, 5)

    def test_the_spread_of_a_constant_residual_is_zero(self) -> None:
        self.assertEqual(robust_spread(causal_residuals(np.full(50, 3.0), 10)), 0.0)

    def test_periods_need_two_cycles_in_the_history(self) -> None:
        config = SeasonalConfig(periods_seconds=(60, 3_600, 86_400), max_history=20_000)
        self.assertEqual(periods_in_readings(config, 10_000), [6, 360, 8_640])
        self.assertEqual(periods_in_readings(config, 1_000), [60, 3_600])
        self.assertEqual(periods_in_readings(config, 0), [])

    def rejected(self, **changes: Any) -> None:
        with self.assertRaises(ValueError):
            SeasonalConfig(**changes)

    def test_a_config_rejects_nonsense(self) -> None:
        self.rejected(trend_window=2)
        self.rejected(min_history=20)
        self.rejected(min_gain=0.0)
        self.rejected(periods_seconds=(0,))
        self.rejected(threshold=0.0)


class DetectionTests(unittest.TestCase):
    def test_a_missing_trough_is_found_where_the_plain_baseline_sees_nothing(self) -> None:
        trace = build({gauge(): missing_trough()})
        table = seasonal_table(trace, CONFIG)
        first = table.alerts()[0]
        self.assertEqual(seconds_of(first.at), 367)
        self.assertEqual(
            (first.rule, first.observer, first.domain),
            (
                "baseline.seasonal_residual",
                "baseline",
                "memory",
            ),
        )
        self.assertEqual(detect(trace, RobustZ()).alerts, ())
        self.assertTrue(any("1 with a seasonal component" in line for line in table.notes))

    def test_a_clean_wave_raises_nothing(self) -> None:
        table = seasonal_table(build({gauge(): wave(600)}), CONFIG)
        self.assertEqual(table.alerts(), ())
        self.assertEqual(table.judged, 1)

    def test_phases_stay_aligned_when_readings_are_missing(self) -> None:
        values: list[float | None] = list(missing_trough())
        generator = random.Random(9)
        for index in range(len(values)):
            if generator.random() < 0.1 and not 360 <= index <= 390:
                values[index] = None
        table = seasonal_table(build({gauge(): values}), CONFIG)
        times = [seconds_of(alert.at) for alert in table.alerts()]
        self.assertTrue(any(365 <= second <= 372 for second in times), times)

    def test_without_two_periods_it_is_a_robust_trend_and_says_so(self) -> None:
        values = steady(100) + [70.0] * 20
        table = seasonal_table(build({gauge(): values}), SeasonalConfig(periods_seconds=(3_600,)))
        (alert,) = table.alerts()
        self.assertEqual(seconds_of(alert.at), 102)
        self.assertTrue(any("0 with a seasonal component" in line for line in table.notes))
        self.assertTrue(any("reduced to a robust trend" in line for line in table.notes))

    def test_a_sustained_level_shift_is_absorbed_by_the_trend(self) -> None:
        values = steady(100) + [70.0] * 100
        alerts = seasonal_table(build({gauge(): values}), CONFIG).alerts()
        self.assertEqual(len(alerts), 1)

    def test_a_slow_ramp_is_not_an_anomaly_for_the_trend(self) -> None:
        values = [40.0 + 0.01 * index for index in range(300)]
        self.assertEqual(seasonal_table(build({gauge(): values}), CONFIG).alerts(), ())

    def test_a_counter_is_judged_by_its_rate(self) -> None:
        total = 0.0
        column: list[float | None] = []
        for index in range(220):
            total += 1_000.0 if index < 150 else 2_000_000.0
            column.append(total)
        alerts = seasonal_table(build({counter(): column}), CONFIG).alerts()
        self.assertEqual(len(alerts), 1)
        self.assertEqual(alerts[0].metric, "net.rx_bytes")
        self.assertEqual(alerts[0].domain, "network")

    def test_the_uptime_is_never_judged(self) -> None:
        series = gauge("host.uptime_seconds", 0, "seconds")
        table = seasonal_table(build({series: [float(index * 3) for index in range(200)]}), CONFIG)
        self.assertEqual((table.judged, table.excluded, table.alerts()), (0, 1, ()))

    def test_the_result_is_deterministic(self) -> None:
        trace = build({gauge(): missing_trough()})
        self.assertEqual(
            seasonal_table(trace, CONFIG).alerts(), seasonal_table(trace, CONFIG).alerts()
        )

    def test_a_lower_threshold_gives_at_least_as_many_alerts(self) -> None:
        table = seasonal_table(build({gauge(): missing_trough()}), CONFIG)
        self.assertGreaterEqual(len(table.alerts_at(2.0)), len(table.alerts_at(9.0)))
