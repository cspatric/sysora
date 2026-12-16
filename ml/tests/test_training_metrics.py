import math
import unittest

from sysora_ml.training.metrics import (
    MetricError,
    average_precision,
    choose_thresholds,
    confusion,
    cutoff,
    roc_auc,
)

SCORES = [0.1, 0.4, 0.35, 0.8]
LABELS = [False, False, True, True]


class RankingTests(unittest.TestCase):
    def test_the_auc_of_the_textbook_example(self) -> None:
        self.assertAlmostEqual(roc_auc(SCORES, LABELS) or 0.0, 0.75)

    def test_a_perfect_and_a_reversed_ranking(self) -> None:
        self.assertEqual(roc_auc([0.1, 0.2, 0.8, 0.9], LABELS), 1.0)
        self.assertEqual(roc_auc([0.9, 0.8, 0.2, 0.1], LABELS), 0.0)

    def test_equal_scores_are_a_coin_flip(self) -> None:
        self.assertEqual(roc_auc([0.5, 0.5, 0.5, 0.5], LABELS), 0.5)

    def test_ties_get_the_average_rank(self) -> None:
        self.assertAlmostEqual(roc_auc([0.2, 0.5, 0.5, 0.9], LABELS) or 0.0, 0.875)

    def test_one_class_gives_no_auc(self) -> None:
        self.assertIsNone(roc_auc([0.1, 0.2], [True, True]))
        self.assertIsNone(roc_auc([0.1, 0.2], [False, False]))
        self.assertIsNone(roc_auc([], []))

    def test_the_average_precision_of_the_textbook_example(self) -> None:
        self.assertAlmostEqual(average_precision(SCORES, LABELS) or 0.0, 5 / 6)

    def test_tied_scores_share_one_precision(self) -> None:
        self.assertEqual(average_precision([0.5, 0.5, 0.5, 0.5], LABELS), 0.5)

    def test_no_positive_gives_no_average_precision(self) -> None:
        self.assertIsNone(average_precision([0.1, 0.2], [False, False]))

    def test_bad_inputs_are_refused(self) -> None:
        with self.assertRaises(MetricError):
            roc_auc([0.1], [True, False])
        with self.assertRaises(MetricError):
            roc_auc([math.nan, 0.2], [True, False])
        with self.assertRaises(MetricError):
            average_precision([math.inf], [True])


class ConfusionTests(unittest.TestCase):
    def test_the_four_counts_and_the_rates(self) -> None:
        counts = confusion([0.9, 0.8, 0.2, 0.1], [True, False, True, False], 0.5)
        self.assertEqual(
            (counts.true_positives, counts.false_positives),
            (1, 1),
        )
        self.assertEqual((counts.true_negatives, counts.false_negatives), (1, 1))
        self.assertEqual(counts.recall, 0.5)
        self.assertEqual(counts.false_positive_rate, 0.5)
        self.assertEqual(counts.precision, 0.5)

    def test_the_threshold_is_inclusive(self) -> None:
        counts = confusion([0.5], [True], 0.5)
        self.assertEqual(counts.true_positives, 1)

    def test_a_rate_without_a_denominator_is_missing(self) -> None:
        counts = confusion([0.1, 0.2], [False, False], 0.9)
        self.assertIsNone(counts.recall)
        self.assertIsNone(counts.precision)
        self.assertEqual(counts.false_positive_rate, 0.0)


class CutoffTests(unittest.TestCase):
    NEGATIVES = tuple(index / 10 for index in range(10))

    def test_the_cutoff_leaves_at_most_the_allowed_share_above_it(self) -> None:
        threshold = cutoff(self.NEGATIVES, 0.1)
        flagged = sum(1 for score in self.NEGATIVES if score >= threshold)
        self.assertEqual(flagged, 1)
        self.assertAlmostEqual(threshold, 0.800001)

    def test_a_rate_below_one_example_flags_none(self) -> None:
        threshold = cutoff(self.NEGATIVES, 0.01)
        self.assertEqual(sum(1 for score in self.NEGATIVES if score >= threshold), 0)

    def test_the_threshold_stays_inside_the_range_of_the_manifest(self) -> None:
        self.assertEqual(cutoff([1.0, 1.0, 1.0], 0.5), 1.0)
        self.assertEqual(cutoff([0.0, 0.0, 0.0], 0.5), 1e-6)

    def test_bad_arguments_are_refused(self) -> None:
        for rate in (0.0, 1.0, -0.1, 1.5):
            with self.subTest(rate=rate), self.assertRaises(MetricError):
                cutoff(self.NEGATIVES, rate)
        with self.assertRaises(MetricError):
            cutoff([], 0.1)


class ThresholdTests(unittest.TestCase):
    def test_critical_is_never_below_warning(self) -> None:
        thresholds = choose_thresholds([index / 100 for index in range(100)], 0.05, 0.01)
        self.assertLess(thresholds.warning, thresholds.critical)
        self.assertLessEqual(thresholds.critical, 1.0)
        thresholds.validate()

    def test_equal_rates_give_equal_thresholds(self) -> None:
        thresholds = choose_thresholds([0.1, 0.2, 0.3, 0.4], 0.25, 0.25)
        self.assertEqual(thresholds.warning, thresholds.critical)

    def test_floors_keep_thresholds_off_a_tight_negative_tail(self) -> None:
        negatives = [index / 1_000_000 for index in range(1_000)]
        bare = choose_thresholds(negatives)
        self.assertLess(bare.critical, 0.01)
        floored = choose_thresholds(negatives, warning_floor=0.5, critical_floor=0.9)
        self.assertEqual((floored.warning, floored.critical), (0.5, 0.9))
        high = choose_thresholds([0.95, 0.97, 0.99], 0.4, 0.4, warning_floor=0.5)
        self.assertGreater(high.warning, 0.95)

    def test_floors_are_scores(self) -> None:
        low = choose_thresholds([0.1, 0.2], 0.5, 0.5, warning_floor=0.9, critical_floor=0.5)
        self.assertEqual((low.warning, low.critical), (0.9, 0.9))
        with self.assertRaises(MetricError):
            choose_thresholds([0.1, 0.2], critical_floor=1.5)
        with self.assertRaises(MetricError):
            choose_thresholds([0.1, 0.2], warning_floor=-0.1)

    def test_the_critical_rate_cannot_exceed_the_warning_rate(self) -> None:
        with self.assertRaises(MetricError):
            choose_thresholds([0.1, 0.2], 0.01, 0.1)


if __name__ == "__main__":
    unittest.main()
