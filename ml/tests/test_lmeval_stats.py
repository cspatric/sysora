import unittest

from sysora_ml.lmeval import bootstrap_mean, paired_difference, rate, wilson_interval


class WilsonTests(unittest.TestCase):
    def test_eight_of_ten_matches_the_hand_computed_interval(self) -> None:
        low, high = wilson_interval(8, 10, 0.95)
        self.assertAlmostEqual(low, 0.4902, places=3)
        self.assertAlmostEqual(high, 0.9433, places=3)

    def test_no_success_has_a_zero_lower_bound_and_a_positive_upper_bound(self) -> None:
        low, high = wilson_interval(0, 10, 0.95)
        self.assertAlmostEqual(low, 0.0, places=12)
        self.assertAlmostEqual(high, 0.2775, places=3)

    def test_every_success_has_an_upper_bound_of_one(self) -> None:
        low, high = wilson_interval(10, 10, 0.95)
        self.assertAlmostEqual(low, 0.7225, places=3)
        self.assertEqual(high, 1.0)

    def test_one_of_one_is_wide(self) -> None:
        low, high = wilson_interval(1, 1, 0.95)
        self.assertAlmostEqual(low, 0.2065, places=3)
        self.assertEqual(high, 1.0)

    def test_a_higher_level_gives_a_wider_interval(self) -> None:
        narrow = wilson_interval(30, 100, 0.90)
        wide = wilson_interval(30, 100, 0.99)
        self.assertLess(wide[0], narrow[0])
        self.assertGreater(wide[1], narrow[1])

    def test_more_trials_narrow_the_interval(self) -> None:
        small = wilson_interval(5, 10)
        large = wilson_interval(500, 1000)
        self.assertLess(large[1] - large[0], small[1] - small[0])

    def test_the_interval_always_holds_the_share_and_stays_in_range(self) -> None:
        for total in (1, 2, 7, 50, 333):
            for successes in range(0, total + 1, max(1, total // 5)):
                low, high = wilson_interval(successes, total)
                self.assertLessEqual(low, successes / total + 1e-12)
                self.assertGreaterEqual(high, successes / total - 1e-12)
                self.assertTrue(0.0 <= low <= high <= 1.0)

    def test_impossible_inputs_are_refused(self) -> None:
        for arguments in ((1, 0), (-1, 5), (6, 5), (1, 5, 0.0), (1, 5, 1.0)):
            with self.subTest(arguments), self.assertRaises(ValueError):
                wilson_interval(*arguments)


class RateTests(unittest.TestCase):
    def test_a_rate_carries_its_counts_and_interval(self) -> None:
        found = rate(8, 10)
        self.assertEqual((found.successes, found.total, found.value), (8, 10, 0.8))
        self.assertAlmostEqual(found.low or 0.0, 0.4902, places=3)
        self.assertAlmostEqual(found.high or 0.0, 0.9433, places=3)
        self.assertEqual(found.level, 0.95)

    def test_nothing_to_count_is_not_a_zero(self) -> None:
        found = rate(0, 0)
        self.assertIsNone(found.value)
        self.assertIsNone(found.low)
        self.assertIsNone(found.high)


class BootstrapTests(unittest.TestCase):
    def test_the_mean_and_a_deterministic_interval(self) -> None:
        values = [1.0, 0.0, 1.0, 1.0, 0.0, 1.0, 0.0, 1.0]
        first = bootstrap_mean(values, resamples=500, seed=3)
        again = bootstrap_mean(values, resamples=500, seed=3)
        other = bootstrap_mean(values, resamples=500, seed=4)
        self.assertEqual(first, again)
        self.assertNotEqual(first.interval, other.interval)
        self.assertEqual(first.value, 0.625)
        assert first.interval is not None
        self.assertLessEqual(first.interval.low, 0.625)
        self.assertGreaterEqual(first.interval.high, 0.625)
        self.assertEqual((first.interval.level, first.interval.resamples), (0.95, 500))

    def test_all_equal_values_have_a_zero_width_interval(self) -> None:
        found = bootstrap_mean([1.0] * 6, resamples=100)
        assert found.interval is not None
        self.assertEqual((found.interval.low, found.interval.high), (1.0, 1.0))

    def test_too_few_tasks_give_a_mean_and_an_explicit_reason(self) -> None:
        found = bootstrap_mean([1.0, 0.0, 1.0])
        self.assertEqual(found.value, 2 / 3)
        self.assertIsNone(found.interval)
        self.assertIn("at least 5 tasks and there are 3", found.reason or "")

    def test_no_task_is_not_a_zero(self) -> None:
        found = bootstrap_mean([])
        self.assertIsNone(found.value)
        self.assertIsNone(found.interval)
        self.assertIsNotNone(found.reason)


class PairedTests(unittest.TestCase):
    def test_the_difference_is_taken_task_by_task(self) -> None:
        first = [1.0, 1.0, 0.0, 1.0, 1.0, 0.0]
        second = [0.0, 1.0, 0.0, 0.0, 1.0, 0.0]
        found = paired_difference(first, second, resamples=500, seed=1)
        self.assertAlmostEqual(found.value or 0.0, 2 / 6)
        assert found.interval is not None
        self.assertGreaterEqual(found.interval.low, 0.0)
        self.assertLessEqual(found.interval.high, 2 / 3 + 1e-9)

    def test_a_consistent_gain_has_an_interval_that_excludes_zero(self) -> None:
        first = [1.0] * 20
        second = [0.0] * 20
        found = paired_difference(first, second, resamples=200)
        assert found.interval is not None
        self.assertEqual((found.value, found.interval.low, found.interval.high), (1.0, 1.0, 1.0))

    def test_identical_arms_have_a_zero_difference(self) -> None:
        values = [1.0, 0.0, 1.0, 0.0, 1.0, 1.0]
        found = paired_difference(values, values, resamples=100)
        assert found.interval is not None
        self.assertEqual((found.value, found.interval.low, found.interval.high), (0.0, 0.0, 0.0))

    def test_pairing_makes_the_interval_narrower_than_unpaired_noise(self) -> None:
        first = [1.0, 0.0] * 10
        second = [1.0, 0.0] * 10
        second[0] = 0.0
        paired = paired_difference(first, second, resamples=500, seed=2)
        assert paired.interval is not None
        self.assertLess(paired.interval.high - paired.interval.low, 0.2)

    def test_different_lengths_are_refused(self) -> None:
        with self.assertRaises(ValueError):
            paired_difference([1.0], [1.0, 0.0])

    def test_too_few_tasks_give_a_difference_without_an_interval(self) -> None:
        found = paired_difference([1.0, 0.0], [0.0, 0.0])
        self.assertEqual(found.value, 0.5)
        self.assertIsNone(found.interval)
        self.assertIn("at least 5 tasks", found.reason or "")

    def test_no_task_is_not_a_zero(self) -> None:
        found = paired_difference([], [])
        self.assertIsNone(found.value)


if __name__ == "__main__":
    unittest.main()
