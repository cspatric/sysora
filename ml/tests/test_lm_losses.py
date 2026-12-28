import math
import unittest

import numpy as np

from sysora_ml.lm import losses

LN2 = math.log(2.0)
LN4 = math.log(4.0)
LN_FOUR_THIRDS = math.log(4.0 / 3.0)
SKEWED = [math.log(3.0), 0.0]


def skewed(batch: int, length: int) -> np.ndarray:
    return np.tile(np.array(SKEWED), (batch, length, 1))


class CrossEntropy(unittest.TestCase):
    def test_uniform_logits_cost_the_log_of_the_vocabulary(self) -> None:
        value = losses.masked_cross_entropy(np.zeros((1, 2, 4)), [[1, 3]], [[1, 1]])
        self.assertAlmostEqual(value, LN4, places=9)

    def test_only_masked_positions_count(self) -> None:
        logits = np.array([[SKEWED, [0.0, 0.0]]])
        labels = [[0, 1]]
        first = losses.masked_cross_entropy(logits, labels, [[1, 0]])
        second = losses.masked_cross_entropy(logits, labels, [[0, 1]])
        both = losses.masked_cross_entropy(logits, labels, [[1, 1]])
        self.assertAlmostEqual(first, -math.log(0.75), places=9)
        self.assertAlmostEqual(second, LN2, places=9)
        self.assertAlmostEqual(both, (-math.log(0.75) + LN2) / 2, places=9)

    def test_a_changed_label_under_a_zero_mask_changes_nothing(self) -> None:
        logits = np.array([[SKEWED, [0.0, 0.0]]])
        left = losses.masked_cross_entropy(logits, [[0, 0]], [[1, 0]])
        right = losses.masked_cross_entropy(logits, [[0, 1]], [[1, 0]])
        self.assertEqual(left, right)

    def test_token_and_sequence_normalization_differ_as_computed_by_hand(self) -> None:
        logits = skewed(2, 3)
        labels = [[1, 0, 0], [0, 0, 0]]
        mask = [[1, 0, 0], [1, 1, 1]]
        token = losses.masked_cross_entropy(logits, labels, mask, "token")
        sequence = losses.masked_cross_entropy(logits, labels, mask, "sequence")
        self.assertAlmostEqual(token, (LN4 + 3 * LN_FOUR_THIRDS) / 4, places=9)
        self.assertAlmostEqual(sequence, (LN4 + LN_FOUR_THIRDS) / 2, places=9)
        self.assertAlmostEqual(token, 0.5623351446, places=9)
        self.assertAlmostEqual(sequence, 0.8369882168, places=9)

    def test_sequence_normalization_skips_sequences_without_trained_tokens(self) -> None:
        logits = skewed(2, 2)
        value = losses.masked_cross_entropy(logits, [[1, 1], [0, 0]], [[1, 1], [0, 0]], "sequence")
        self.assertAlmostEqual(value, LN4, places=9)

    def test_boolean_masks_work_like_integer_masks(self) -> None:
        logits = skewed(1, 2)
        flags = losses.masked_cross_entropy(logits, [[1, 0]], np.array([[True, False]]))
        numbers = losses.masked_cross_entropy(logits, [[1, 0]], [[1, 0]])
        self.assertEqual(flags, numbers)

    def test_large_logits_do_not_overflow(self) -> None:
        logits = np.array([[[1.0e4, 0.0], [1.0e4, 0.0]]])
        right = losses.masked_cross_entropy(logits, [[0, 0]], [[1, 1]])
        wrong = losses.masked_cross_entropy(logits, [[1, 1]], [[1, 1]])
        self.assertAlmostEqual(right, 0.0, places=9)
        self.assertAlmostEqual(wrong, 1.0e4, places=3)

    def test_a_constant_added_to_the_logits_changes_nothing(self) -> None:
        generator = np.random.default_rng(7)
        logits = generator.normal(size=(2, 5, 7))
        labels = generator.integers(0, 7, size=(2, 5))
        mask = generator.integers(0, 2, size=(2, 5))
        mask[:, 0] = 1
        base = losses.masked_cross_entropy(logits, labels, mask)
        moved = losses.masked_cross_entropy(logits + 123.5, labels, mask)
        self.assertAlmostEqual(base, moved, places=9)

    def test_the_log_softmax_rows_sum_to_one(self) -> None:
        generator = np.random.default_rng(3)
        rows = np.exp(losses.log_softmax(generator.normal(size=(2, 3, 6)), temperature=1.7))
        self.assertTrue(np.allclose(rows.sum(axis=-1), 1.0))

    def test_sequence_cross_entropy_returns_one_value_per_sequence(self) -> None:
        values = losses.sequence_cross_entropy(
            skewed(2, 3), [[1, 0, 0], [0, 0, 0]], [[1, 0, 0], [1, 1, 1]]
        )
        self.assertEqual(values.shape, (2,))
        self.assertAlmostEqual(float(values[0]), LN4, places=9)
        self.assertAlmostEqual(float(values[1]), LN_FOUR_THIRDS, places=9)

    def test_sequence_cross_entropy_refuses_an_empty_sequence(self) -> None:
        with self.assertRaisesRegex(losses.LossError, "at least one trained token"):
            losses.sequence_cross_entropy(skewed(2, 2), [[0, 0], [0, 0]], [[1, 1], [0, 0]])

    def test_sequence_log_probs_sum_the_masked_tokens(self) -> None:
        values = losses.sequence_log_probs(skewed(1, 2), [[0, 1]], [[1, 1]])
        self.assertAlmostEqual(float(values[0]), math.log(0.75) + math.log(0.25), places=9)
        self.assertAlmostEqual(float(values[0]), -1.6739764335, places=9)
        masked = losses.sequence_log_probs(skewed(1, 2), [[0, 1]], [[1, 0]])
        self.assertAlmostEqual(float(masked[0]), math.log(0.75), places=9)


class Alignment(unittest.TestCase):
    def test_the_causal_shift_pairs_each_position_with_the_next_token(self) -> None:
        logits = np.arange(3 * 6, dtype=float).reshape(1, 3, 6) / 10
        scores, labels, mask = losses.shift_for_causal(logits, [[5, 1, 2]], [[0, 1, 1]])
        self.assertEqual(scores.shape, (1, 2, 6))
        self.assertTrue(np.array_equal(scores, logits[:, :2]))
        self.assertEqual(labels.tolist(), [[1, 2]])
        self.assertEqual(mask.tolist(), [[1.0, 1.0]])

    def test_the_first_token_is_never_a_label(self) -> None:
        logits = np.zeros((1, 3, 6))
        _, labels, mask = losses.shift_for_causal(logits, [[5, 1, 2]], [[1, 0, 1]])
        self.assertEqual(labels.tolist(), [[1, 2]])
        self.assertEqual(mask.tolist(), [[0.0, 1.0]])

    def test_a_single_position_cannot_be_shifted(self) -> None:
        with self.assertRaisesRegex(losses.LossError, "at least two positions"):
            losses.shift_for_causal(np.zeros((1, 1, 6)), [[1]], [[1]])

    def test_shapes_must_agree(self) -> None:
        with self.assertRaisesRegex(losses.LossError, "shape of the logits"):
            losses.shift_for_causal(np.zeros((1, 3, 6)), [[1, 2]], [[1, 1, 1]])


class Distillation(unittest.TestCase):
    def test_forward_kl_matches_the_hand_computed_value(self) -> None:
        value = losses.forward_kl(np.zeros((1, 1, 2)), skewed(1, 1), [[1]])
        expected = 0.75 * math.log(1.5) + 0.25 * math.log(0.5)
        self.assertAlmostEqual(value, expected, places=9)
        self.assertAlmostEqual(value, 0.1308120360, places=9)

    def test_forward_kl_is_zero_for_equal_distributions(self) -> None:
        value = losses.forward_kl(skewed(1, 2), skewed(1, 2), [[1, 1]])
        self.assertAlmostEqual(value, 0.0, places=12)

    def test_forward_kl_is_never_negative(self) -> None:
        generator = np.random.default_rng(11)
        for _ in range(20):
            student = generator.normal(size=(2, 3, 5))
            teacher = generator.normal(size=(2, 3, 5))
            self.assertGreaterEqual(losses.forward_kl(student, teacher, np.ones((2, 3))), 0.0)

    def test_a_temperature_softens_both_distributions(self) -> None:
        sharp = losses.forward_kl(np.zeros((1, 1, 2)), skewed(1, 1), [[1]], temperature=1.0)
        soft = losses.forward_kl(np.zeros((1, 1, 2)), skewed(1, 1), [[1]], temperature=2.0)
        teacher = 1.0 / (1.0 + math.exp(-0.5 * math.log(3.0)))
        expected = teacher * math.log(teacher / 0.5) + (1 - teacher) * math.log((1 - teacher) / 0.5)
        self.assertAlmostEqual(soft, expected, places=9)
        self.assertAlmostEqual(soft, 0.03634, places=4)
        self.assertLess(soft, sharp)

    def test_forward_kl_counts_only_masked_tokens(self) -> None:
        student = np.zeros((1, 2, 2))
        teacher = np.array([[SKEWED, SKEWED]])
        teacher[0, 1] = [0.0, 0.0]
        first = losses.forward_kl(student, teacher, [[1, 0]])
        second = losses.forward_kl(student, teacher, [[0, 1]])
        self.assertAlmostEqual(first, 0.1308120360, places=9)
        self.assertAlmostEqual(second, 0.0, places=12)

    def test_the_mix_weights_the_soft_and_the_hard_term(self) -> None:
        result = losses.distillation_loss(
            np.zeros((1, 1, 2)), skewed(1, 1), [[0]], [[1]], temperature=1.0, alpha=0.5
        )
        self.assertAlmostEqual(result.hard, LN2, places=9)
        self.assertAlmostEqual(result.soft, 0.1308120360, places=9)
        self.assertAlmostEqual(result.loss, 0.5 * 0.1308120360 + 0.5 * LN2, places=9)
        self.assertAlmostEqual(result.loss, 0.4119796083, places=9)

    def test_alpha_one_is_the_scaled_soft_term_and_alpha_zero_the_hard_term(self) -> None:
        student = np.zeros((1, 1, 2))
        soft = losses.distillation_loss(
            student, skewed(1, 1), [[0]], [[1]], temperature=2.0, alpha=1.0
        )
        hard = losses.distillation_loss(
            student, skewed(1, 1), [[0]], [[1]], temperature=2.0, alpha=0.0
        )
        self.assertAlmostEqual(soft.loss, 4.0 * soft.soft, places=9)
        self.assertAlmostEqual(soft.loss, 0.14536, places=4)
        self.assertAlmostEqual(hard.loss, LN2, places=9)

    def test_alpha_outside_the_unit_interval_is_refused(self) -> None:
        for alpha in (-0.1, 1.1):
            with self.assertRaisesRegex(losses.LossError, "alpha"):
                losses.distillation_loss(
                    np.zeros((1, 1, 2)),
                    skewed(1, 1),
                    [[0]],
                    [[1]],
                    temperature=1.0,
                    alpha=alpha,
                )

    def test_mismatched_teacher_shapes_are_refused(self) -> None:
        with self.assertRaisesRegex(losses.LossError, "same shape"):
            losses.forward_kl(np.zeros((1, 1, 2)), np.zeros((1, 1, 3)), [[1]])

    def test_the_temperature_must_be_positive(self) -> None:
        for temperature in (0.0, -1.0, math.inf, math.nan):
            with self.assertRaisesRegex(losses.LossError, "temperature"):
                losses.log_softmax(np.zeros((1, 1, 2)), temperature)

    def test_weighted_example_loss_is_a_weighted_mean(self) -> None:
        self.assertAlmostEqual(losses.weighted_example_loss([1.0, 3.0], [1.0, 1.0]), 2.0)
        self.assertAlmostEqual(losses.weighted_example_loss([1.0, 3.0], [3.0, 1.0]), 1.5)
        self.assertAlmostEqual(losses.weighted_example_loss([1.0, 3.0], [0.25, 0.75]), 2.5)

    def test_weighted_example_loss_refuses_bad_weights(self) -> None:
        for weights in ([0.0, 0.0], [-1.0, 2.0], [1.0]):
            with self.assertRaises(losses.LossError):
                losses.weighted_example_loss([1.0, 3.0], weights)


class Preference(unittest.TestCase):
    def test_the_sigmoid_loss_matches_the_hand_computed_value(self) -> None:
        result = losses.preference_loss([-10.0], [-12.0], [-11.0], [-11.0], beta=0.1)
        self.assertAlmostEqual(result.loss, math.log1p(math.exp(-0.2)), places=9)
        self.assertAlmostEqual(result.loss, 0.5981388693, places=9)
        self.assertAlmostEqual(result.chosen_reward, 0.1, places=9)
        self.assertAlmostEqual(result.rejected_reward, -0.1, places=9)
        self.assertAlmostEqual(result.reward_margin, 0.2, places=9)
        self.assertEqual(result.accuracy, 1.0)

    def test_the_ipo_loss_matches_the_hand_computed_value(self) -> None:
        result = losses.preference_loss([-10.0], [-12.0], [-11.0], [-11.0], beta=0.1, variant="ipo")
        self.assertAlmostEqual(result.loss, (2.0 - 1.0 / 0.2) ** 2, places=9)
        self.assertAlmostEqual(result.loss, 9.0, places=9)

    def test_two_pairs_average_loss_margin_and_accuracy(self) -> None:
        result = losses.preference_loss(
            [-10.0, -8.0], [-12.0, -7.0], [-11.0, -8.0], [-11.0, -8.0], beta=0.1
        )
        self.assertAlmostEqual(result.per_pair[0], 0.5981388693, places=9)
        self.assertAlmostEqual(result.per_pair[1], 0.7443966600, places=9)
        self.assertAlmostEqual(result.loss, 0.6712677647, places=9)
        self.assertAlmostEqual(result.reward_margin, 0.05, places=9)
        self.assertAlmostEqual(result.accuracy, 0.5, places=9)

    def test_a_policy_equal_to_the_reference_costs_the_log_of_two(self) -> None:
        values = [-5.0, -6.0]
        sigmoid = losses.preference_loss(values, values, values, values, beta=0.3)
        ipo = losses.preference_loss(values, values, values, values, beta=0.5, variant="ipo")
        self.assertAlmostEqual(sigmoid.loss, LN2, places=9)
        self.assertAlmostEqual(ipo.loss, 1.0, places=9)
        self.assertEqual(sigmoid.accuracy, 0.0)

    def test_a_larger_gap_in_favour_of_the_chosen_answer_lowers_the_loss(self) -> None:
        small = losses.preference_loss([-1.0], [-2.0], [-1.0], [-1.0], beta=1.0)
        large = losses.preference_loss([-1.0], [-9.0], [-1.0], [-1.0], beta=1.0)
        self.assertLess(large.loss, small.loss)

    def test_the_reference_enters_the_gap(self) -> None:
        with_reference = losses.preference_loss([-1.0], [-2.0], [-1.0], [-5.0], beta=1.0)
        without = losses.preference_loss([-1.0], [-2.0], [-1.0], [-2.0], beta=1.0)
        self.assertAlmostEqual(with_reference.loss, math.log1p(math.exp(3.0)), places=9)
        self.assertAlmostEqual(with_reference.loss, 3.0485874, places=6)
        self.assertAlmostEqual(without.loss, LN2, places=9)

    def test_a_huge_negative_gap_does_not_overflow(self) -> None:
        result = losses.preference_loss([-1.0e4], [0.0], [0.0], [0.0], beta=1.0)
        self.assertTrue(math.isfinite(result.loss))
        self.assertAlmostEqual(result.loss, 1.0e4, places=3)

    def test_a_tie_in_the_rewards_is_not_counted_as_correct(self) -> None:
        result = losses.preference_loss([-1.0], [-1.0], [-1.0], [-1.0], beta=1.0)
        self.assertEqual(result.accuracy, 0.0)

    def test_bad_arguments_are_refused(self) -> None:
        values = [-1.0]
        for beta in (0.0, -0.1, math.inf):
            with self.assertRaisesRegex(losses.LossError, "beta"):
                losses.preference_loss(values, values, values, values, beta=beta)
        with self.assertRaisesRegex(losses.LossError, "variant"):
            losses.preference_loss(values, values, values, values, beta=0.1, variant="hinge")
        with self.assertRaisesRegex(losses.LossError, "same length"):
            losses.preference_loss(values, values, values, [-1.0, -2.0], beta=0.1)
        with self.assertRaises(losses.LossError):
            losses.preference_loss([math.nan], values, values, values, beta=0.1)


class Metrics(unittest.TestCase):
    def test_uniform_logits_have_the_vocabulary_size_as_perplexity(self) -> None:
        value = losses.perplexity(np.zeros((1, 3, 4)), [[0, 1, 2]], [[1, 1, 1]])
        self.assertAlmostEqual(value, 4.0, places=9)

    def test_perplexity_is_the_exponential_of_the_token_mean(self) -> None:
        logits = np.array([[SKEWED, [0.0, 0.0]]])
        value = losses.perplexity(logits, [[0, 1]], [[1, 1]])
        self.assertAlmostEqual(value, math.exp((-math.log(0.75) + LN2) / 2), places=9)

    def test_an_overflowing_perplexity_is_infinite(self) -> None:
        logits = np.array([[[1.0e4, 0.0]]])
        self.assertEqual(losses.perplexity(logits, [[1]], [[1]]), math.inf)

    def test_token_accuracy_counts_masked_argmax_hits(self) -> None:
        logits = np.array([[[2.0, 0.0, 0.0], [0.0, 3.0, 0.0], [0.0, 0.0, 1.0]]])
        labels = [[0, 0, 2]]
        self.assertAlmostEqual(losses.token_accuracy(logits, labels, [[1, 1, 1]]), 2 / 3)
        self.assertAlmostEqual(losses.token_accuracy(logits, labels, [[1, 0, 1]]), 1.0)
        self.assertAlmostEqual(losses.token_accuracy(logits, labels, [[0, 1, 0]]), 0.0)


class Validation(unittest.TestCase):
    def test_the_mask_must_select_a_token(self) -> None:
        with self.assertRaisesRegex(losses.LossError, "selects no token"):
            losses.masked_cross_entropy(np.zeros((1, 2, 3)), [[0, 1]], [[0, 0]])

    def test_the_mask_must_be_binary(self) -> None:
        with self.assertRaisesRegex(losses.LossError, "only 0 and 1"):
            losses.masked_cross_entropy(np.zeros((1, 2, 3)), [[0, 1]], [[1, 2]])

    def test_labels_must_be_in_the_vocabulary(self) -> None:
        for labels in ([[0, 3]], [[0, -1]]):
            with self.assertRaisesRegex(losses.LossError, "labels must be from 0 to 2"):
                losses.masked_cross_entropy(np.zeros((1, 2, 3)), labels, [[1, 1]])

    def test_labels_must_be_integers(self) -> None:
        with self.assertRaisesRegex(losses.LossError, "integers"):
            losses.masked_cross_entropy(np.zeros((1, 2, 3)), [[0.0, 1.0]], [[1, 1]])

    def test_logits_must_be_finite_and_three_dimensional(self) -> None:
        bad = np.zeros((1, 2, 3))
        bad[0, 0, 0] = np.nan
        with self.assertRaisesRegex(losses.LossError, "finite"):
            losses.masked_cross_entropy(bad, [[0, 1]], [[1, 1]])
        with self.assertRaisesRegex(losses.LossError, "3 dimensions"):
            losses.masked_cross_entropy(np.zeros((2, 3)), [[0, 1]], [[1, 1]])
        with self.assertRaisesRegex(losses.LossError, "must not be empty"):
            losses.masked_cross_entropy(np.zeros((1, 0, 3)), [[]], [[]])

    def test_shapes_must_agree(self) -> None:
        with self.assertRaisesRegex(losses.LossError, "shape of the logits"):
            losses.masked_cross_entropy(np.zeros((1, 2, 3)), [[0, 1, 2]], [[1, 1]])
        with self.assertRaisesRegex(losses.LossError, "shape of the logits"):
            losses.masked_cross_entropy(np.zeros((1, 2, 3)), [[0, 1]], [[1, 1, 1]])

    def test_an_unknown_normalization_is_refused(self) -> None:
        with self.assertRaisesRegex(losses.LossError, "normalization"):
            losses.masked_cross_entropy(np.zeros((1, 2, 3)), [[0, 1]], [[1, 1]], "mean")


if __name__ == "__main__":
    unittest.main()
