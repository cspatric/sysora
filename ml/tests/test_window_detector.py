import random
import unittest

import numpy as np
from numpy.typing import NDArray

from sysora_ml.evaluation import Series
from sysora_ml.evaluation.scores import ScoreTable
from sysora_ml.evaluation.window_detector import (
    IsolationForestModel,
    WindowConfig,
    scikit_learn_available,
    window_features,
    window_table,
)
from tracekit import START, build, gauge, noisy

FloatArray = NDArray[np.float64]
TICKS = 300
JUMP_FROM = 180
JUMP_TO = 230
LOOSE = WindowConfig(threshold=0.1, persistence=2, recovery=3)


class DeviationShare:
    def __init__(self) -> None:
        self.centre = np.zeros(0)
        self.spread = np.zeros(0)
        self.fitted_on = 0
        self.saw_nan = False

    def fit(self, features: FloatArray) -> None:
        self.saw_nan = bool(np.isnan(features).any())
        self.fitted_on = len(features)
        self.centre = np.median(features, axis=0)
        self.spread = np.maximum(1.4826 * np.median(np.abs(features - self.centre), axis=0), 0.05)

    def score(self, features: FloatArray) -> FloatArray:
        self.saw_nan = self.saw_nan or bool(np.isnan(features).any())
        deviating = np.abs(features - self.centre) / self.spread > 5.0
        share: FloatArray = deviating.mean(axis=1)
        return share


def seconds_of(at: int) -> int:
    return (at - START) // 1_000


def two_series(jump: bool = True, seed: int = 1) -> dict[Series, list[float]]:
    generator = random.Random(seed)
    memory = noisy(generator, TICKS, 40.0, 0.3)
    cpu = noisy(generator, TICKS, 20.0, 0.3)
    if jump:
        for index in range(JUMP_FROM, JUMP_TO):
            memory[index] += 30.0
    return {gauge("mem.used_percent", 0): memory, gauge("cpu.usage_percent", 1): cpu}


def run(
    columns: dict[Series, list[float]],
    config: WindowConfig = LOOSE,
    model: DeviationShare | None = None,
) -> ScoreTable:
    return window_table(build(columns), config, model or DeviationShare())


class FeatureTests(unittest.TestCase):
    def test_the_features_of_a_window(self) -> None:
        matrix = np.array([[1.0], [2.0], [3.0], [4.0], [5.0], [6.0]])
        features = window_features(matrix, np.array([0, 2], dtype=np.int64), 4)
        self.assertEqual(features.shape, (2, 1, 5))
        mean, std, low, high, change = features[0, 0]
        self.assertAlmostEqual(float(mean), 2.5)
        self.assertAlmostEqual(float(std), float(np.std([1, 2, 3, 4])))
        self.assertEqual((float(low), float(high)), (1.0, 4.0))
        self.assertAlmostEqual(float(change), 2.0)
        self.assertAlmostEqual(float(features[1, 0, 0]), 4.5)

    def test_missing_values_are_ignored_and_empty_windows_are_nan(self) -> None:
        matrix = np.array([[1.0], [np.nan], [3.0], [np.nan], [np.nan], [np.nan]])
        features = window_features(matrix, np.array([0, 2], dtype=np.int64), 4)
        self.assertAlmostEqual(float(features[0, 0, 0]), 2.0)
        self.assertAlmostEqual(float(features[1, 0, 0]), 3.0)
        empty = window_features(np.full((6, 1), np.nan), np.array([0], dtype=np.int64), 4)
        self.assertTrue(np.isnan(empty).all())


class WindowDetectorTests(unittest.TestCase):
    def test_a_quiet_run_raises_nothing(self) -> None:
        self.assertEqual(run(two_series(jump=False)).alerts(), ())

    def test_a_jump_after_the_fit_raises_in_the_domain_of_the_series(self) -> None:
        alerts = run(two_series()).alerts()
        self.assertTrue(alerts)
        self.assertGreaterEqual(seconds_of(alerts[0].at), JUMP_FROM)
        self.assertLess(seconds_of(alerts[0].at), JUMP_FROM + 15)
        self.assertEqual({alert.domain for alert in alerts}, {"memory"})
        self.assertEqual(alerts[0].metric, "mem.used_percent")
        self.assertEqual(
            (alerts[0].observer, alerts[0].rule), ("baseline", "baseline.window_forest")
        )

    def test_the_first_part_of_the_run_is_what_the_model_learns(self) -> None:
        model = DeviationShare()
        table = run(two_series(), model=model)
        self.assertEqual(model.fitted_on, 56)
        self.assertTrue(any("fitted on the first 120 ticks" in note for note in table.notes))
        self.assertEqual((table.series, table.judged), (2, 2))

    def test_the_persistence_filters_a_short_disturbance(self) -> None:
        columns = two_series(jump=False)
        memory = next(iter(columns.values()))
        memory[200] += 30.0
        patient = WindowConfig(threshold=0.1, persistence=10, recovery=3)
        self.assertEqual(run(columns, patient).alerts(), ())
        self.assertTrue(run(columns, LOOSE).alerts_at(0.05))

    def test_an_alert_names_the_domains_of_the_most_deviating_series(self) -> None:
        network = noisy(random.Random(4), TICKS, 100.0, 0.5)
        for index in range(JUMP_FROM, JUMP_TO):
            network[index] += 60.0
        columns = two_series()
        columns[gauge("net.rx_packets", 2, "count")] = network
        wide = WindowConfig(threshold=0.1, persistence=2, recovery=3, attribution=2)
        self.assertEqual(
            {alert.domain for alert in run(columns, wide).alerts()}, {"memory", "network"}
        )
        narrow = WindowConfig(threshold=0.1, persistence=2, recovery=3, attribution=1)
        self.assertEqual(len({alert.domain for alert in run(columns, narrow).alerts()}), 1)

    def test_a_series_that_is_missing_in_the_fit_is_left_out(self) -> None:
        late: list[float | None] = [None] * 150 + [5.0] * (TICKS - 150)
        columns: dict[Series, list[float | None]] = {}
        for series, values in two_series(jump=False).items():
            columns[series] = list(values)
        columns[gauge("load.avg1", 2, "ratio")] = late
        table = window_table(build(columns), WindowConfig(), DeviationShare())
        self.assertEqual((table.series, table.judged), (3, 2))

    def test_gaps_never_reach_the_model_as_missing_numbers(self) -> None:
        generator = random.Random(2)
        columns: dict[Series, list[float | None]] = {}
        for series, values in two_series().items():
            columns[series] = [None if generator.random() < 0.1 else value for value in values]
        model = DeviationShare()
        window_table(build(columns), LOOSE, model)
        self.assertFalse(model.saw_nan)
        self.assertGreater(model.fitted_on, 0)

    def test_too_few_windows_is_reported_and_judges_nothing(self) -> None:
        table = window_table(build({gauge(): [40.0] * 30}), WindowConfig(), DeviationShare())
        self.assertEqual((table.channels, table.judged, table.alerts()), ((), 0, ()))
        self.assertTrue(any("B3 judged nothing" in note for note in table.notes))

    def test_the_config_rejects_nonsense(self) -> None:
        for window, stride, fraction in ((3, 1, 0.4), (10, 0, 0.4), (10, 2, 0.0), (10, 2, 1.0)):
            with self.assertRaises(ValueError):
                WindowConfig(window=window, stride=stride, fit_fraction=fraction)


@unittest.skipUnless(scikit_learn_available(), "scikit-learn is not installed")
class IsolationForestTests(unittest.TestCase):
    def test_the_real_model_finds_the_jump_and_is_deterministic(self) -> None:
        trace = build(two_series())
        config = WindowConfig(threshold=0.6)
        first = window_table(trace, config)
        again = window_table(trace, config)
        self.assertEqual(first.alerts(), again.alerts())
        alerts = first.alerts()
        self.assertTrue(alerts)
        self.assertGreaterEqual(seconds_of(alerts[0].at), JUMP_FROM)
        self.assertEqual(alerts[0].domain, "memory")

    def test_the_real_model_is_quiet_on_a_quiet_run(self) -> None:
        table = window_table(build(two_series(jump=False)), WindowConfig(threshold=0.7))
        self.assertEqual(table.alerts(), ())

    def test_scores_are_higher_for_outliers(self) -> None:
        normal = np.random.default_rng(0).normal(0.0, 1.0, size=(60, 4))
        model = IsolationForestModel(seed=1)
        model.fit(normal)
        inside = float(model.score(np.zeros((1, 4)))[0])
        outside = float(model.score(np.full((1, 4), 12.0))[0])
        self.assertGreater(outside, inside)


class WithoutAFitTests(unittest.TestCase):
    def test_the_real_model_must_be_fitted_before_scoring(self) -> None:
        with self.assertRaises(RuntimeError):
            IsolationForestModel().score(np.zeros((1, 2)))
