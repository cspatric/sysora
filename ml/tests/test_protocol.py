import unittest

from sysora_ml.evaluation import EvaluationError
from sysora_ml.evaluation.metrics import RunScore, recall
from sysora_ml.evaluation.protocol import (
    DEFAULT_FAMILY,
    Comparison,
    evaluate_family,
    holm_bonferroni,
    parse_family,
    require_runs,
    sign_flip_test,
)

FAMILY_TEXT = """
schema = 1
name = "declared"
alpha = 0.05

[[comparison]]
first = "b0"
second = "b1"
metric = "recall"

[[comparison]]
first = "b0"
second = "b3"
metric = "false_alarms_per_day"
"""


def run(detected: int, faults: int = 1, spurious: int = 0, alerts: int = 0) -> RunScore:
    return RunScore(
        faults=faults,
        detected=detected,
        alerts=alerts,
        relevant=alerts - spurious,
        unattributed=0,
        spurious=spurious,
        known=0,
        fault_free_ms=86_400_000,
        delays_ms=(1_000,) * detected,
        outcomes=(),
    )


class HolmTests(unittest.TestCase):
    def test_the_classic_step_down(self) -> None:
        adjusted = holm_bonferroni([0.01, 0.04, 0.03], 0.05)
        self.assertEqual([round(item.adjusted or 0.0, 6) for item in adjusted], [0.03, 0.06, 0.06])
        self.assertEqual([item.reject for item in adjusted], [True, False, False])

    def test_a_test_that_was_not_run_still_counts_in_the_family(self) -> None:
        adjusted = holm_bonferroni([0.01, 0.04, 0.03, None], 0.05)
        self.assertEqual(
            [round(item.adjusted or 0.0, 6) for item in adjusted[:3]], [0.04, 0.09, 0.09]
        )
        self.assertIsNone(adjusted[3].adjusted)
        self.assertIsNone(adjusted[3].reject)
        self.assertEqual([item.reject for item in adjusted[:3]], [True, False, False])

    def test_the_adjusted_values_never_decrease_with_the_raw_ones_and_stay_below_one(self) -> None:
        raw = [0.5, 0.001, 0.2, 0.9, 0.02]
        adjusted = holm_bonferroni(raw)
        ordered = sorted(range(len(raw)), key=lambda index: raw[index])
        values = [adjusted[index].adjusted or 0.0 for index in ordered]
        self.assertEqual(values, sorted(values))
        self.assertLessEqual(max(values), 1.0)
        for item in adjusted:
            self.assertGreaterEqual(item.adjusted or 0.0, item.p_value or 0.0)

    def test_everything_rejects_when_every_value_is_tiny(self) -> None:
        self.assertTrue(all(item.reject for item in holm_bonferroni([1e-6] * 8)))

    def test_nothing_in_the_family_is_fine(self) -> None:
        self.assertEqual(holm_bonferroni([]), ())


class SignFlipTests(unittest.TestCase):
    def test_five_runs_that_all_agree_give_the_smallest_possible_exact_value(self) -> None:
        first = [run(1)] * 5
        second = [run(0)] * 5
        result = sign_flip_test(first, second, recall)
        self.assertEqual(result.p_value, 2 / 32)
        self.assertEqual(result.difference, 1.0)
        self.assertIn("exact over 32 sign flips", result.method or "")

    def test_identical_runs_have_a_value_of_one(self) -> None:
        runs = [run(1), run(0), run(1), run(1), run(0), run(1)]
        result = sign_flip_test(runs, runs, recall)
        self.assertEqual(result.p_value, 1.0)
        self.assertEqual(result.difference, 0.0)

    def test_a_mixed_result_is_not_significant(self) -> None:
        first = [run(1), run(0), run(1), run(0), run(1), run(0)]
        second = [run(0), run(1), run(0), run(1), run(0), run(1)]
        result = sign_flip_test(first, second, recall)
        self.assertEqual(result.difference, 0.0)
        self.assertEqual(result.p_value, 1.0)

    def test_fewer_than_five_runs_say_so(self) -> None:
        result = sign_flip_test([run(1)] * 4, [run(0)] * 4, recall)
        self.assertIsNone(result.p_value)
        self.assertEqual(
            result.reason, "at least 5 runs per condition are required and there are 4"
        )
        self.assertEqual(require_runs(5), None)

    def test_many_runs_use_a_seeded_monte_carlo(self) -> None:
        first = [run(1)] * 16
        second = [run(0)] * 16
        result = sign_flip_test(first, second, recall, permutations=2_000, seed=4)
        self.assertIn("seeded Monte Carlo over 2000 sign flips (seed 4)", result.method or "")
        self.assertLess(result.p_value or 1.0, 0.01)
        again = sign_flip_test(first, second, recall, permutations=2_000, seed=4)
        self.assertEqual(result, again)

    def test_a_statistic_with_nothing_to_measure_is_not_a_zero(self) -> None:
        result = sign_flip_test([run(0, faults=0)] * 6, [run(0, faults=0)] * 6, recall)
        self.assertIsNone(result.p_value)
        self.assertIn("nothing to measure", result.reason or "")

    def test_the_two_sides_must_have_the_same_runs(self) -> None:
        with self.assertRaises(EvaluationError):
            sign_flip_test([run(1)] * 5, [run(1)] * 6, recall)


class FamilyTests(unittest.TestCase):
    def test_a_family_is_data_with_a_stable_digest(self) -> None:
        family = parse_family(FAMILY_TEXT)
        self.assertEqual(family.name, "declared")
        self.assertEqual(family.comparisons[1], Comparison("b0", "b3", "false_alarms_per_day"))
        reordered = parse_family(
            FAMILY_TEXT.replace("alpha = 0.05\n", "").replace(
                'name = "declared"', 'alpha = 0.05\nname = "declared"'
            )
        )
        self.assertEqual(family.digest(), reordered.digest())
        other = parse_family(FAMILY_TEXT.replace('metric = "recall"', 'metric = "precision"'))
        self.assertNotEqual(family.digest(), other.digest())
        self.assertEqual(len(family.digest()), 64)

    def test_the_default_family_is_fixed(self) -> None:
        self.assertEqual(len(DEFAULT_FAMILY.comparisons), 8)
        self.assertEqual(
            DEFAULT_FAMILY.digest(),
            "b2ed26223bf106e103fcf9004f60b531e599871f97d97570ffd755a20a74a506",
        )

    def test_bad_families_are_refused(self) -> None:
        bad = (
            "schema = 2\nname = 'x'\n",
            "schema = 1\n",
            "schema = 1\nname = 'x'\n",
            "schema = 1\nname = 'x'\nalpha = 2\n"
            "[[comparison]]\nfirst='a'\nsecond='b'\nmetric='recall'\n",
            "schema = 1\nname = 'x'\n[[comparison]]\nfirst='a'\nsecond='a'\nmetric='recall'\n",
            "schema = 1\nname = 'x'\n[[comparison]]\nfirst='a'\nsecond='b'\nmetric='speed'\n",
            "schema = 1\nname = 'x'\n[[comparison]]\nfirst='a'\nsecond='b'\n",
            "schema = 1\nname = 'x'\n[[comparison]]\nfirst='a'\nsecond='b'\nmetric='recall'\n"
            "[[comparison]]\nfirst='a'\nsecond='b'\nmetric='recall'\n",
            "not toml [",
        )
        for text in bad:
            with self.assertRaises(EvaluationError, msg=text):
                parse_family(text)

    def test_the_outcomes_follow_the_declared_order_and_correct_together(self) -> None:
        family = parse_family(FAMILY_TEXT)
        scores = {
            "b0": {f"run-{index}": run(0) for index in range(6)},
            "b1": {f"run-{index}": run(1) for index in range(6)},
        }
        outcomes = evaluate_family(family, scores, resamples=200, seed=1)
        self.assertEqual([item.comparison for item in outcomes], list(family.comparisons))
        first, second = outcomes
        self.assertEqual(first.difference.value, -1.0)
        self.assertLess(first.test.p_value or 1.0, 0.05)
        self.assertEqual(first.adjusted.adjusted, min(1.0, 2 * (first.test.p_value or 0.0)))
        self.assertIn("b3 was not run", second.test.reason or "")
        self.assertIsNone(second.adjusted.adjusted)
        self.assertIsNone(second.difference.value)

    def test_only_the_runs_that_both_detectors_have_are_compared(self) -> None:
        family = parse_family(FAMILY_TEXT)
        scores = {
            "b0": {f"run-{index}": run(0) for index in range(4)},
            "b1": {f"run-{index}": run(1) for index in range(2, 8)},
        }
        first, _ = evaluate_family(family, scores, resamples=50)
        self.assertIsNone(first.test.p_value)
        self.assertIn(
            "at least 5 runs per condition are required and there are 2", first.test.reason or ""
        )
