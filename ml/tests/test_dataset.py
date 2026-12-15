import tempfile
import unittest
from pathlib import Path

from synthetic import LEVEL, write_run
from sysora_ml.training.dataset import (
    DatasetError,
    Example,
    RunStats,
    assign_runs,
    build_dataset,
    check_split,
    select,
)
from sysora_ml.training.labels import DuringFaults, FutureLevel
from sysora_ml.training.runs import discover_runs
from sysora_ml.training.windows import FeatureKey

USED = FeatureKey.of("mem.used_percent")
PRESSURE = FeatureKey.of("pressure.some_avg10", {"resource": "memory"})
WINDOW = 10


def stats(name: str, positives: int) -> RunStats:
    return RunStats(
        name,
        rounds=100,
        ready=90,
        unlabeled=0,
        positives=positives,
        negatives=90 - positives,
        truncated=False,
    )


class BuildDatasetTests(unittest.TestCase):
    def setUp(self) -> None:
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)

    def test_windows_are_labeled_from_the_fault_timeline(self) -> None:
        write_run(self.root, "a", seed=1)
        runs = discover_runs(self.root)
        dataset = build_dataset(
            runs, [USED, PRESSURE], window=WINDOW, rule=DuringFaults(frozenset({"memory"}))
        )
        (stat,) = dataset.runs
        self.assertEqual(stat.rounds, 900)
        self.assertEqual(stat.ready, 900 - WINDOW + 1)
        self.assertEqual(stat.positives + stat.negatives + stat.unlabeled, stat.ready)
        self.assertGreater(stat.positives, 100)
        self.assertGreater(stat.unlabeled, 0)
        self.assertEqual(dataset.interval_ms, 1_000)
        self.assertEqual(dataset.window, WINDOW)
        self.assertEqual(len(dataset.examples), stat.positives + stat.negatives)
        example = dataset.examples[0]
        self.assertEqual(len(example.windows), 2)
        self.assertEqual(len(example.windows[0]), WINDOW)

    def test_windows_are_labeled_from_the_trace_itself(self) -> None:
        write_run(self.root, "a", seed=2, timeline=False)
        runs = discover_runs(self.root)
        rule = FutureLevel(USED, level=LEVEL, horizon_ms=20_000)
        dataset = build_dataset(runs, [USED, PRESSURE], window=WINDOW, rule=rule)
        self.assertGreater(dataset.positives, 20)
        self.assertGreater(dataset.negatives, 500)
        self.assertEqual(dataset.positives + dataset.negatives, len(dataset.examples))

    def test_the_runs_must_share_one_interval(self) -> None:
        write_run(self.root, "a", seed=1)
        write_run(self.root, "b", seed=2, interval_ms=2_000)
        with self.assertRaisesRegex(DatasetError, "different intervals"):
            build_dataset(
                discover_runs(self.root),
                [USED],
                window=WINDOW,
                rule=DuringFaults(frozenset({"memory"})),
            )

    def test_run_names_must_be_unique(self) -> None:
        write_run(self.root, "a", seed=1)
        run = discover_runs(self.root)[0]
        with self.assertRaisesRegex(DatasetError, "unique"):
            build_dataset([run, run], [USED], window=WINDOW, rule=DuringFaults(frozenset()))

    def test_at_least_one_run_is_needed(self) -> None:
        with self.assertRaises(DatasetError):
            build_dataset([], [USED], window=WINDOW, rule=DuringFaults(frozenset()))

    def test_a_feature_the_trace_lacks_gives_no_example(self) -> None:
        write_run(self.root, "a", seed=1)
        dataset = build_dataset(
            discover_runs(self.root),
            [USED, FeatureKey.of("not.there")],
            window=WINDOW,
            rule=DuringFaults(frozenset({"memory"})),
        )
        self.assertEqual(dataset.examples, ())
        self.assertEqual(dataset.runs[0].ready, 0)

    def test_select_keeps_the_examples_of_the_named_runs(self) -> None:
        write_run(self.root, "a", seed=1)
        write_run(self.root, "b", seed=2)
        dataset = build_dataset(
            discover_runs(self.root),
            [USED],
            window=WINDOW,
            rule=DuringFaults(frozenset({"memory"})),
        )
        only_b = select(dataset, ["b"])
        self.assertTrue(only_b)
        self.assertEqual({example.run for example in only_b}, {"b"})


class AssignRunsTests(unittest.TestCase):
    def names(self) -> list[RunStats]:
        return [stats(f"p{index}", 10) for index in range(10)] + [
            stats(f"n{index}", 0) for index in range(3)
        ]

    def test_named_runs_are_held_out_and_the_rest_train(self) -> None:
        assignment = assign_runs(self.names(), validation=["p1"], test=["p2", "n0"])
        self.assertEqual(assignment.validation, ("p1",))
        self.assertEqual(assignment.test, ("p2", "n0"))
        self.assertEqual(len(assignment.train), 10)
        self.assertNotIn("p1", assignment.train)

    def test_unknown_and_repeated_runs_are_refused(self) -> None:
        with self.assertRaisesRegex(DatasetError, "unknown runs: zzz"):
            assign_runs(self.names(), validation=["zzz"])
        with self.assertRaisesRegex(DatasetError, "two splits"):
            assign_runs(self.names(), validation=["p1"], test=["p1"])

    def test_the_automatic_split_is_stratified_and_repeatable(self) -> None:
        first = assign_runs(self.names(), seed=3)
        again = assign_runs(self.names(), seed=3)
        self.assertEqual(first, again)
        positives = {
            name for name in (*first.train, *first.validation, *first.test) if name[0] == "p"
        }
        self.assertEqual(len(positives), 10)
        for part in (first.train, first.validation, first.test):
            self.assertTrue(any(name.startswith("p") for name in part))
        self.assertTrue(any(name.startswith("n") for name in first.test))
        every = [*first.train, *first.validation, *first.test]
        self.assertEqual(sorted(every), sorted(item.name for item in self.names()))

    def test_another_seed_can_choose_other_runs(self) -> None:
        splits = {assign_runs(self.names(), seed=seed).test for seed in range(8)}
        self.assertGreater(len(splits), 1)

    def test_a_group_of_fewer_than_three_runs_stays_in_training(self) -> None:
        assignment = assign_runs([stats("a", 5), stats("b", 5)], seed=0)
        self.assertEqual(assignment.train, ("a", "b"))
        self.assertEqual((assignment.validation, assignment.test), ((), ()))


class CheckSplitTests(unittest.TestCase):
    def test_a_split_needs_both_classes(self) -> None:
        positive = Example("r", 0, ((1.0,),), True)
        negative = Example("r", 1, ((1.0,),), False)
        check_split("train", [positive, negative])
        with self.assertRaisesRegex(DatasetError, "validation split has no positive"):
            check_split("validation", [negative])
        with self.assertRaisesRegex(DatasetError, "test split has no negative"):
            check_split("test", [positive])
        with self.assertRaises(DatasetError):
            check_split("test", [])


if __name__ == "__main__":
    unittest.main()
