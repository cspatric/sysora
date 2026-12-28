import random
import unittest

from sysora_ml.lm import batching
from sysora_ml.lm.examples import Example, Preference

PAD = 99


def example(
    name: str, length: int, *, start: int = 1, trained_from: int = 1, weight: float = 1.0
) -> Example:
    ids = tuple(range(start, start + length))
    mask = tuple(1 if index >= trained_from else 0 for index in range(length))
    return Example(name, f"task-{name}", ids, mask, "hard", weight)


class Order(unittest.TestCase):
    def test_the_order_is_a_permutation(self) -> None:
        order = batching.epoch_order(20, 7, 0)
        self.assertEqual(sorted(order), list(range(20)))

    def test_the_order_is_deterministic(self) -> None:
        self.assertEqual(batching.epoch_order(30, 7, 3), batching.epoch_order(30, 7, 3))

    def test_the_seed_and_the_epoch_change_the_order(self) -> None:
        base = batching.epoch_order(30, 7, 0)
        self.assertNotEqual(base, batching.epoch_order(30, 8, 0))
        self.assertNotEqual(base, batching.epoch_order(30, 7, 1))

    def test_an_empty_order_and_bad_arguments(self) -> None:
        self.assertEqual(batching.epoch_order(0, 1, 0), [])
        with self.assertRaises(batching.BatchingError):
            batching.epoch_order(-1, 1, 0)
        with self.assertRaises(batching.BatchingError):
            batching.epoch_order(3, 1, -1)


class Collating(unittest.TestCase):
    def test_rows_are_padded_to_the_longest_one(self) -> None:
        rows = [batching.single_row(example("a", 3)), batching.single_row(example("b", 5))]
        batch = batching.collate(rows, PAD)
        self.assertEqual(batch.input_ids, ((1, 2, 3, PAD, PAD), (1, 2, 3, 4, 5)))
        self.assertEqual(batch.attention_mask, ((1, 1, 1, 0, 0), (1, 1, 1, 1, 1)))
        self.assertEqual(batch.loss_mask, ((0, 1, 1, 0, 0), (0, 1, 1, 1, 1)))
        self.assertEqual(batch.position_ids, ((0, 1, 2, 0, 0), (0, 1, 2, 3, 4)))
        self.assertEqual(batch.weights, (1.0, 1.0))

    def test_padding_is_never_trained(self) -> None:
        rows = [batching.single_row(example("a", 2)), batching.single_row(example("b", 6))]
        batch = batching.collate(rows, PAD)
        for ids, attention, mask in zip(
            batch.input_ids, batch.attention_mask, batch.loss_mask, strict=True
        ):
            for token, seen, trained in zip(ids, attention, mask, strict=True):
                if token == PAD:
                    self.assertEqual((seen, trained), (0, 0))

    def test_an_empty_batch_is_refused(self) -> None:
        with self.assertRaisesRegex(batching.BatchingError, "at least one row"):
            batching.collate([], PAD)

    def test_the_weights_follow_the_examples(self) -> None:
        rows = [
            batching.single_row(example("a", 3, weight=0.25)),
            batching.single_row(example("b", 3)),
        ]
        self.assertEqual(batching.collate(rows, PAD).weights, (0.25, 1.0))


class Batches(unittest.TestCase):
    def setUp(self) -> None:
        self.examples = [example(name, 3 + index) for index, name in enumerate("abcde")]

    def contents(self, found: list[batching.Batch]) -> list[tuple[int, ...]]:
        rows = []
        for batch in found:
            for ids, attention in zip(batch.input_ids, batch.attention_mask, strict=True):
                rows.append(
                    tuple(token for token, seen in zip(ids, attention, strict=True) if seen)
                )
        return rows

    def test_every_example_appears_once_in_batches_of_the_requested_size(self) -> None:
        found = batching.batches(self.examples, 2, pad_id=PAD, seed=1, epoch=0)
        self.assertEqual([len(batch.input_ids) for batch in found], [2, 2, 1])
        self.assertEqual(
            sorted(self.contents(found)), sorted(item.input_ids for item in self.examples)
        )

    def test_the_same_seed_gives_the_same_batches(self) -> None:
        left = batching.batches(self.examples, 2, pad_id=PAD, seed=1, epoch=0)
        right = batching.batches(self.examples, 2, pad_id=PAD, seed=1, epoch=0)
        self.assertEqual(left, right)

    def test_another_epoch_reshuffles(self) -> None:
        many = [example(str(index), 3, start=10 * index + 1) for index in range(30)]
        first = batching.batches(many, 5, pad_id=PAD, seed=1, epoch=0)
        second = batching.batches(many, 5, pad_id=PAD, seed=1, epoch=1)
        self.assertNotEqual(first, second)

    def test_no_example_is_merged_with_another_without_packing(self) -> None:
        found = batching.batches(self.examples, 5, pad_id=PAD, seed=1, epoch=0)
        for row in found[0].position_ids:
            self.assertEqual(row[0], 0)
            self.assertEqual(list(row[: max(row) + 1]), list(range(max(row) + 1)))

    def test_a_bad_batch_size_is_refused(self) -> None:
        with self.assertRaisesRegex(batching.BatchingError, "batch size"):
            batching.batches(self.examples, 0, pad_id=PAD, seed=1, epoch=0)

    def test_packing_needs_the_maximum_length(self) -> None:
        with self.assertRaisesRegex(batching.BatchingError, "maximum length"):
            batching.batches(self.examples, 2, pad_id=PAD, seed=1, epoch=0, pack=True)

    def test_packed_batches_hold_whole_examples_up_to_the_limit(self) -> None:
        found = batching.batches(
            self.examples, 2, pad_id=PAD, seed=1, epoch=0, pack=True, max_length=10
        )
        rows = self.contents(found)
        self.assertTrue(all(len(row) <= 10 for row in rows))
        self.assertEqual(sum(len(row) for row in rows), sum(item.length for item in self.examples))


class Packing(unittest.TestCase):
    def test_next_fit_packing_restarts_the_positions(self) -> None:
        items = [example("a", 3), example("b", 4), example("c", 2), example("d", 5)]
        rows = batching.pack_rows(items, 8)
        self.assertEqual(len(rows), 2)
        self.assertEqual(rows[0].input_ids, (1, 2, 3, 1, 2, 3, 4))
        self.assertEqual(rows[0].position_ids, (0, 1, 2, 0, 1, 2, 3))
        self.assertEqual(rows[0].loss_mask, (0, 1, 1, 0, 1, 1, 1))
        self.assertEqual(rows[1].position_ids, (0, 1, 0, 1, 2, 3, 4))
        self.assertEqual([row.weight for row in rows], [1.0, 1.0])

    def test_an_example_longer_than_the_limit_is_refused(self) -> None:
        with self.assertRaisesRegex(batching.BatchingError, "longer than 8 tokens"):
            batching.pack_rows([example("a", 9)], 8)

    def test_the_row_count_matches_the_packing(self) -> None:
        generator = random.Random(5)
        for _ in range(25):
            lengths = [generator.randint(1, 12) for _ in range(generator.randint(1, 15))]
            items = [example(str(index), length) for index, length in enumerate(lengths)]
            self.assertEqual(
                batching.packed_row_count(lengths, 12), len(batching.pack_rows(items, 12))
            )

    def test_the_row_count_refuses_a_sequence_that_cannot_fit(self) -> None:
        with self.assertRaises(batching.BatchingError):
            batching.packed_row_count([3, 13], 12)
        self.assertEqual(batching.packed_row_count([], 12), 0)


class Pairs(unittest.TestCase):
    def test_chosen_and_rejected_batches_stay_aligned(self) -> None:
        pairs = [
            Preference(
                f"t{index}", example(f"c{index}", 3 + index), example(f"r{index}", 2 + index)
            )
            for index in range(5)
        ]
        found = batching.pair_batches(pairs, 2, pad_id=PAD, seed=3, epoch=0)
        self.assertEqual([len(batch.chosen.input_ids) for batch in found], [2, 2, 1])
        for batch in found:
            self.assertEqual(len(batch.chosen.input_ids), len(batch.rejected.input_ids))
        widths = sorted(len(row) for batch in found for row in batch.chosen.input_ids)
        self.assertEqual(
            widths,
            sorted(
                max(len(row) for row in batch.chosen.input_ids)
                for batch in found
                for _ in batch.chosen.input_ids
            ),
        )

    def test_a_bad_batch_size_is_refused(self) -> None:
        with self.assertRaises(batching.BatchingError):
            batching.pair_batches([], 0, pad_id=PAD, seed=1, epoch=0)


class Steps(unittest.TestCase):
    def test_steps_round_up(self) -> None:
        self.assertEqual(batching.steps_per_epoch(6, 2, 1), 3)
        self.assertEqual(batching.steps_per_epoch(6, 2, 2), 2)
        self.assertEqual(batching.steps_per_epoch(7, 3, 1), 3)
        self.assertEqual(batching.steps_per_epoch(1, 8, 4), 1)
        self.assertEqual(batching.steps_per_epoch(0, 2, 1), 0)

    def test_bad_arguments_are_refused(self) -> None:
        for arguments in ((-1, 1, 1), (1, 0, 1), (1, 1, 0)):
            with self.assertRaises(batching.BatchingError):
                batching.steps_per_epoch(*arguments)


if __name__ == "__main__":
    unittest.main()
