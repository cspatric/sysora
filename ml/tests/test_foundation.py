import random
import unittest
from collections.abc import Mapping, Sequence
from statistics import NormalDist
from typing import Any

from sysora_ml.evaluation import EvaluationError, Timeline
from sysora_ml.evaluation.detectors import CATALOG, INTERFACE_ONLY
from sysora_ml.evaluation.foundation import (
    NOT_RUN,
    ForecastConfig,
    forecast_detector,
    forecast_table,
)
from tracekit import START, build, gauge, noisy

Z = NormalDist().inv_cdf(0.9)
TICKS = 400
SPIKE = range(200, 212)


class LastValue:
    def __init__(self, spread: float = 1.0) -> None:
        self.spread = spread
        self.calls = 0
        self.longest = 0

    def forecast(
        self, history: Sequence[float], horizon: int, quantiles: Sequence[float]
    ) -> Mapping[float, Sequence[float]]:
        self.calls += 1
        self.longest = max(self.longest, len(history))
        last = history[-1]
        low, middle, high = quantiles
        return {
            low: [last - Z * self.spread] * horizon,
            middle: [last] * horizon,
            high: [last + Z * self.spread] * horizon,
        }


class Knowing:
    def __init__(self, future: Sequence[float], offset: float = 0.0, band: float = 0.5) -> None:
        self.future = future
        self.offset = offset
        self.band = band

    def forecast(
        self, history: Sequence[float], horizon: int, quantiles: Sequence[float]
    ) -> Mapping[float, Sequence[float]]:
        ahead = self.future[len(history) : len(history) + horizon]
        ahead = list(ahead) + [ahead[-1]] * (horizon - len(ahead))
        low, middle, high = quantiles
        return {
            low: [value + self.offset - self.band for value in ahead],
            middle: [value + self.offset for value in ahead],
            high: [value + self.offset + self.band for value in ahead],
        }


def with_spike() -> list[float]:
    values = noisy(random.Random(3), TICKS, 40.0, 0.2)
    for index in SPIKE:
        values[index] += 25.0
    return values


class ForecastResidualTests(unittest.TestCase):
    def test_a_spike_against_a_flat_forecast_is_an_alert(self) -> None:
        run = forecast_table(build({gauge(): with_spike()}), LastValue(), ForecastConfig())
        alerts = run.alerts()
        self.assertTrue(alerts)
        first = (alerts[0].at - START) // 1_000
        self.assertGreaterEqual(first, SPIKE.start)
        self.assertLess(first, SPIKE.start + 10)
        self.assertEqual(
            (alerts[0].observer, alerts[0].rule), ("baseline", "baseline.forecast_residual")
        )

    def test_a_quiet_series_raises_nothing(self) -> None:
        values = noisy(random.Random(3), TICKS, 40.0, 0.2)
        run = forecast_table(build({gauge(): values}), LastValue(), ForecastConfig())
        self.assertEqual(run.alerts(), ())

    def test_the_model_gets_the_history_and_never_more_than_the_context(self) -> None:
        model = LastValue()
        forecast_table(
            build({gauge(): with_spike()}), model, ForecastConfig(context=100, min_history=40)
        )
        self.assertGreater(model.calls, 5)
        self.assertEqual(model.longest, 100)

    def test_one_forecast_serves_the_whole_horizon(self) -> None:
        model = LastValue()
        config = ForecastConfig(min_history=64, horizon=8)
        forecast_table(build({gauge(): with_spike()}), model, config)
        self.assertEqual(model.calls, (TICKS - 64 + 7) // 8)

    def test_the_coverage_of_the_stated_interval_is_measured(self) -> None:
        values = with_spike()
        trace = build({gauge(): values})
        wide = ForecastConfig(horizon=4, min_history=64, context=TICKS)
        exact = forecast_table(trace, Knowing(values), wide)
        self.assertEqual(exact.coverage.rate, 1.0)
        self.assertEqual(exact.coverage.nominal, 0.8)
        self.assertAlmostEqual(exact.coverage.deviation or 0.0, 0.2)
        far = forecast_table(trace, Knowing(values, offset=100.0), wide)
        self.assertEqual(far.coverage.rate, 0.0)
        self.assertEqual(far.coverage.total, TICKS - 64)

    def test_a_series_too_short_for_a_forecast_has_no_coverage_and_says_so(self) -> None:
        run = forecast_table(build({gauge(): [40.0] * 30}), LastValue(), ForecastConfig())
        self.assertIsNone(run.coverage.rate)
        self.assertEqual((run.table.judged, run.alerts()), (0, ()))

    def test_a_model_that_breaks_the_protocol_is_an_error(self) -> None:
        class Silent:
            def forecast(
                self, history: Sequence[float], horizon: int, quantiles: Sequence[float]
            ) -> Mapping[float, Sequence[float]]:
                return {}

        class Short:
            def forecast(
                self, history: Sequence[float], horizon: int, quantiles: Sequence[float]
            ) -> Mapping[float, Sequence[float]]:
                return {quantile: [1.0] for quantile in quantiles}

        class Crossed:
            def forecast(
                self, history: Sequence[float], horizon: int, quantiles: Sequence[float]
            ) -> Mapping[float, Sequence[float]]:
                low, middle, high = quantiles
                return {low: [9.0] * horizon, middle: [5.0] * horizon, high: [1.0] * horizon}

        trace = build({gauge(): [40.0] * 100})
        for model in (Silent(), Short(), Crossed()):
            with self.assertRaises(EvaluationError):
                forecast_table(trace, model, ForecastConfig())

    def rejected(self, **changes: Any) -> None:
        with self.assertRaises(ValueError):
            ForecastConfig(**changes)

    def test_the_config_is_checked(self) -> None:
        self.rejected(horizon=0)
        self.rejected(level=1.0)
        self.rejected(context=10, min_history=20)
        self.rejected(threshold=0.0)

    def test_it_plugs_into_the_detector_interface(self) -> None:
        trace = build({gauge(): with_spike()})
        detector = forecast_detector(LastValue())
        table = detector.table
        assert table is not None
        self.assertEqual(detector.id, "b4")
        self.assertEqual(detector.alerts(trace, Timeline(())), table(trace).alerts())


class CatalogTests(unittest.TestCase):
    def test_b4_is_an_interface_that_was_not_run(self) -> None:
        info = next(item for item in CATALOG if item.id == "b4")
        self.assertEqual(info.status, INTERFACE_ONLY)
        self.assertIn(NOT_RUN, info.detail)
        self.assertEqual(NOT_RUN, "not run: model not available on this host")
