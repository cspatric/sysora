import unittest

from sysora_ml.evaluation import EvaluationError
from sysora_ml.evaluation.calibration import (
    NO_INTERVALS,
    NO_PROBABILITIES,
    expected_calibration_error,
    interval_coverage,
    within_tolerance,
)


class CalibrationErrorTests(unittest.TestCase):
    def test_a_calibrated_forecaster_has_no_error(self) -> None:
        cases = [(0.9, True)] * 9 + [(0.9, False)] + [(0.1, True)] + [(0.1, False)] * 9
        result = expected_calibration_error(cases)
        self.assertIsNotNone(result.ece)
        self.assertAlmostEqual(result.ece if result.ece is not None else 1.0, 0.0)
        self.assertEqual(result.count, 20)
        self.assertEqual(sum(item.count for item in result.bins), 20)

    def test_an_overconfident_forecaster_is_weighted_by_the_bins(self) -> None:
        cases = [(0.8, True)] * 5 + [(0.8, False)] * 5 + [(0.2, False)] * 10
        result = expected_calibration_error(cases)
        self.assertAlmostEqual(result.ece or 0.0, 0.5 * 0.3 + 0.5 * 0.2)
        bin_08 = next(item for item in result.bins if item.low == 0.8)
        self.assertEqual((bin_08.count, bin_08.observed_rate), (10, 0.5))
        self.assertAlmostEqual(bin_08.mean_confidence or 0.0, 0.8)

    def test_a_probability_of_one_lands_in_the_last_bin(self) -> None:
        result = expected_calibration_error([(1.0, True), (0.0, False)])
        self.assertEqual(result.bins[-1].count, 1)
        self.assertEqual(result.bins[0].count, 1)
        self.assertEqual(result.ece, 0.0)

    def test_nothing_stated_is_unavailable_and_not_zero(self) -> None:
        result = expected_calibration_error([])
        self.assertIsNone(result.ece)
        self.assertEqual(result.reason, NO_PROBABILITIES)

    def test_few_cases_carry_a_caveat(self) -> None:
        self.assertIn("too thin", expected_calibration_error([(0.5, True)] * 3).caveat or "")
        self.assertIsNone(expected_calibration_error([(0.5, True)] * 40).caveat)

    def test_a_value_that_is_not_a_probability_is_refused(self) -> None:
        for bad in (-0.1, 1.1, float("nan")):
            with self.assertRaises(EvaluationError):
                expected_calibration_error([(bad, True)])
        with self.assertRaises(EvaluationError):
            expected_calibration_error([(0.5, True)], bins=0)


class CoverageTests(unittest.TestCase):
    def test_the_share_of_actual_values_inside_their_interval(self) -> None:
        cases = [(0.0, 1.0, 0.5), (0.0, 1.0, 1.0), (0.0, 1.0, 2.0), (-1.0, 0.0, -0.5)]
        result = interval_coverage(cases, nominal=0.8)
        self.assertEqual((result.covered, result.total, result.rate), (3, 4, 0.75))
        self.assertAlmostEqual(result.deviation or 0.0, -0.05)
        self.assertTrue(within_tolerance(result, 0.05))
        self.assertFalse(within_tolerance(result, 0.04))

    def test_no_nominal_level_means_no_deviation(self) -> None:
        result = interval_coverage([(0.0, 1.0, 0.5)])
        self.assertIsNone(result.deviation)
        self.assertIsNone(within_tolerance(result, 0.05))

    def test_no_intervals_is_unavailable_and_not_zero(self) -> None:
        result = interval_coverage([], nominal=0.8)
        self.assertIsNone(result.rate)
        self.assertEqual(result.reason, NO_INTERVALS)

    def test_bad_intervals_are_refused(self) -> None:
        with self.assertRaises(EvaluationError):
            interval_coverage([(2.0, 1.0, 1.5)])
        with self.assertRaises(EvaluationError):
            interval_coverage([(0.0, float("nan"), 1.5)])
        with self.assertRaises(EvaluationError):
            interval_coverage([(0.0, 1.0, 0.5)], nominal=1.0)
