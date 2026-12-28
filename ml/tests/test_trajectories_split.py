import datetime
import random
import unittest
from collections.abc import Mapping, Sequence
from dataclasses import replace

from sysora_ml.trajectories.record import Trajectory
from sysora_ml.trajectories.split import (
    HELD_OUT,
    TRAIN,
    VALIDATION,
    Leak,
    SplitError,
    find_leaks,
    group_keys,
    split_records,
)
from test_trajectories_builders import record

UTC = datetime.UTC


def trajectory(
    number: int, repository: str | None, incident: str | None, day: int = 1
) -> Trajectory:
    return record(
        f"traj-{number}",
        repository=repository,
        incident=incident,
        task_id=f"task-{number}",
        created_at=f"2026-12-{day:02d}T10:00:00Z",
    )


def independent(count: int) -> list[Trajectory]:
    return [trajectory(number, f"repo-{number}", f"incident-{number}") for number in range(count)]


def ids(records: Sequence[Trajectory]) -> list[str]:
    return sorted(item.id for item in records)


def where(splits: Mapping[str, Sequence[Trajectory]], identifier: str) -> str:
    return next(name for name, records in splits.items() if identifier in ids(records))


class GroupKeyTests(unittest.TestCase):
    def test_a_trajectory_is_grouped_by_its_repository_and_its_incident(self) -> None:
        self.assertEqual(
            group_keys(trajectory(1, "repo-a", "incident-1")),
            ("repository:repo-a", "incident:incident-1"),
        )

    def test_either_one_is_enough(self) -> None:
        self.assertEqual(group_keys(trajectory(1, "repo-a", None)), ("repository:repo-a",))
        self.assertEqual(group_keys(trajectory(1, None, "incident-1")), ("incident:incident-1",))

    def test_a_repository_and_an_incident_with_the_same_name_are_different_groups(self) -> None:
        keys = group_keys(trajectory(1, "same", "same"))
        self.assertEqual(len(set(keys)), 2)


class SplitTests(unittest.TestCase):
    def test_every_trajectory_lands_in_exactly_one_split(self) -> None:
        records = independent(20)
        result = split_records(records, seed=3, held_out_fraction=0.2, validation_fraction=0.1)
        placed = [item.id for name in (TRAIN, VALIDATION, HELD_OUT) for item in result.splits[name]]
        self.assertEqual(sorted(placed), ids(records))
        self.assertEqual(len(placed), len(set(placed)))

    def test_the_shares_follow_the_fractions_when_groups_are_single(self) -> None:
        result = split_records(
            independent(20), seed=3, held_out_fraction=0.2, validation_fraction=0.1
        )
        self.assertEqual(len(result.splits[HELD_OUT]), 4)
        self.assertEqual(len(result.splits[VALIDATION]), 2)
        self.assertEqual(len(result.splits[TRAIN]), 14)

    def test_the_same_seed_gives_the_same_split_and_another_seed_a_different_one(self) -> None:
        records = independent(30)
        first = split_records(records, seed=11, held_out_fraction=0.3)
        again = split_records(records, seed=11, held_out_fraction=0.3)
        other = split_records(records, seed=12, held_out_fraction=0.3)
        self.assertEqual(ids(first.splits[HELD_OUT]), ids(again.splits[HELD_OUT]))
        self.assertNotEqual(ids(first.splits[HELD_OUT]), ids(other.splits[HELD_OUT]))

    def test_the_order_of_the_input_does_not_change_the_split(self) -> None:
        records = independent(30)
        shuffled = list(reversed(records))
        first = split_records(records, seed=5, held_out_fraction=0.3)
        second = split_records(shuffled, seed=5, held_out_fraction=0.3)
        self.assertEqual(ids(first.splits[HELD_OUT]), ids(second.splits[HELD_OUT]))

    def test_trajectories_of_one_repository_stay_together(self) -> None:
        records = [
            trajectory(1, "repo-a", "incident-1"),
            trajectory(2, "repo-a", "incident-2"),
            trajectory(3, "repo-a", "incident-3"),
            *[
                trajectory(number, f"repo-{number}", f"incident-{number}")
                for number in range(10, 30)
            ],
        ]
        for seed in range(10):
            result = split_records(records, seed=seed, held_out_fraction=0.3)
            self.assertEqual(
                len({where(result.splits, f"traj-{number}") for number in (1, 2, 3)}), 1
            )

    def test_trajectories_of_one_incident_stay_together_across_repositories(self) -> None:
        records = [
            trajectory(1, "repo-a", "incident-9"),
            trajectory(2, "repo-b", "incident-9"),
            trajectory(3, "repo-c", "incident-9"),
            *[
                trajectory(number, f"repo-{number}", f"incident-{number}")
                for number in range(10, 30)
            ],
        ]
        for seed in range(10):
            result = split_records(records, seed=seed, held_out_fraction=0.3)
            self.assertEqual(
                len({where(result.splits, f"traj-{number}") for number in (1, 2, 3)}), 1
            )

    def test_a_chain_of_shared_groups_is_one_component(self) -> None:
        records = [
            trajectory(1, "repo-a", "incident-1"),
            trajectory(2, "repo-b", "incident-1"),
            trajectory(3, "repo-b", "incident-2"),
            trajectory(4, "repo-c", "incident-2"),
            *[
                trajectory(number, f"repo-{number}", f"incident-{number}")
                for number in range(10, 30)
            ],
        ]
        for seed in range(10):
            result = split_records(records, seed=seed, held_out_fraction=0.3)
            self.assertEqual(
                len({where(result.splits, f"traj-{number}") for number in (1, 2, 3, 4)}), 1
            )

    def test_trajectories_with_only_an_incident_or_only_a_repository_are_grouped_too(self) -> None:
        records = [
            trajectory(101, None, "incident-x"),
            trajectory(102, None, "incident-x"),
            trajectory(103, "repo-x", None),
            trajectory(104, "repo-x", None),
            *independent(20),
        ]
        for seed in range(6):
            result = split_records(records, seed=seed, held_out_fraction=0.3)
            self.assertEqual(where(result.splits, "traj-101"), where(result.splits, "traj-102"))
            self.assertEqual(where(result.splits, "traj-103"), where(result.splits, "traj-104"))

    def test_no_repository_and_no_incident_is_ever_in_two_splits(self) -> None:
        generator = random.Random(2026)
        for round_number in range(25):
            records = []
            for number in range(60):
                cluster = generator.randrange(25)
                repository = f"repo-{cluster}-{generator.randrange(2)}"
                incident = f"incident-{cluster}-{generator.randrange(2)}"
                records.append(
                    trajectory(number, repository if generator.random() < 0.9 else None, incident)
                )
            result = split_records(
                records, seed=round_number, held_out_fraction=0.25, validation_fraction=0.15
            )
            self.assertEqual(find_leaks(result.splits), [])
            self.assertEqual(
                sorted(item.id for records_ in result.splits.values() for item in records_),
                ids(records),
            )

    def test_the_summary_lists_the_groups_of_every_split(self) -> None:
        result = split_records(independent(10), seed=1, held_out_fraction=0.2)
        listed = sorted(key for keys in result.groups.values() for key in keys)
        self.assertEqual(len(listed), 10)
        self.assertTrue(all(key.startswith(("repository:", "incident:")) for key in listed))


class CutoffTests(unittest.TestCase):
    def test_groups_with_a_later_trajectory_are_held_out_entirely(self) -> None:
        records = [
            trajectory(1, "repo-a", "incident-1", day=1),
            trajectory(2, "repo-a", "incident-2", day=20),
            trajectory(3, "repo-b", "incident-3", day=2),
            trajectory(4, "repo-c", "incident-4", day=25),
            *[
                trajectory(number, f"repo-{number}", f"incident-{number}", day=3)
                for number in range(10, 30)
            ],
        ]
        cutoff = datetime.datetime(2026, 12, 10, tzinfo=UTC)
        result = split_records(records, seed=4, held_out_fraction=0.1, cutoff=cutoff)
        held = ids(result.splits[HELD_OUT])
        self.assertIn("traj-1", held)
        self.assertIn("traj-2", held)
        self.assertIn("traj-4", held)
        self.assertEqual(result.forced_by_cutoff, 3)
        self.assertEqual(find_leaks(result.splits), [])
        self.assertEqual(where(result.splits, "traj-3"), TRAIN)

    def test_forced_groups_count_toward_the_held_out_share(self) -> None:
        records = [
            trajectory(1, "repo-a", "incident-1", day=20),
            trajectory(2, "repo-b", "incident-2", day=20),
            *[
                trajectory(number, f"repo-{number}", f"incident-{number}", day=3)
                for number in range(10, 18)
            ],
        ]
        cutoff = datetime.datetime(2026, 12, 10, tzinfo=UTC)
        result = split_records(records, seed=4, held_out_fraction=0.2, cutoff=cutoff)
        self.assertEqual(ids(result.splits[HELD_OUT]), ["traj-1", "traj-2"])

    def test_a_cutoff_needs_a_time_on_every_trajectory(self) -> None:
        records = independent(5)
        records[2] = record("traj-2", repository="repo-2", incident="incident-2", task_id="task-2")
        with self.assertRaises(SplitError) as raised:
            split_records(
                records,
                seed=1,
                held_out_fraction=0.2,
                cutoff=datetime.datetime(2026, 12, 10, tzinfo=UTC),
            )
        self.assertIn("traj-2", str(raised.exception))

    def test_every_trajectory_needs_a_time_even_in_a_group_that_is_already_late(self) -> None:
        late = trajectory(101, "repo-x", "incident-x", day=20)
        undated = record("traj-102", repository="repo-x", incident="incident-x", task_id="task-102")
        with self.assertRaises(SplitError) as raised:
            split_records(
                [late, undated, *independent(5)],
                seed=1,
                held_out_fraction=0.2,
                cutoff=datetime.datetime(2026, 12, 10, tzinfo=UTC),
            )
        self.assertIn("traj-102", str(raised.exception))

    def test_a_cutoff_without_a_zone_is_refused(self) -> None:
        with self.assertRaises(SplitError):
            split_records(
                independent(5),
                seed=1,
                held_out_fraction=0.2,
                cutoff=datetime.datetime(2026, 12, 10),
            )


class RefusalTests(unittest.TestCase):
    def test_fractions_must_be_in_range(self) -> None:
        for held_out, validation in ((-0.1, 0.0), (1.0, 0.0), (0.2, -0.1), (0.6, 0.4), (0.5, 0.6)):
            with (
                self.subTest(held_out=held_out, validation=validation),
                self.assertRaises(SplitError),
            ):
                split_records(
                    independent(10),
                    seed=1,
                    held_out_fraction=held_out,
                    validation_fraction=validation,
                )

    def test_nothing_to_split_is_an_error(self) -> None:
        with self.assertRaises(SplitError):
            split_records([], seed=1, held_out_fraction=0.2)

    def test_too_few_groups_for_the_shares_are_an_error(self) -> None:
        with self.assertRaises(SplitError) as raised:
            split_records(independent(2), seed=1, held_out_fraction=0.9)
        self.assertIn("too few", str(raised.exception))

    def test_one_group_of_everything_cannot_be_split(self) -> None:
        records = [trajectory(number, "repo-a", f"incident-{number}") for number in range(6)]
        with self.assertRaises(SplitError):
            split_records(records, seed=1, held_out_fraction=0.3)

    def test_a_held_out_share_that_rounds_to_nothing_is_an_error_when_asked_for(self) -> None:
        with self.assertRaises(SplitError) as raised:
            split_records(independent(3), seed=1, held_out_fraction=0.1)
        self.assertIn("held-out", str(raised.exception))

    def test_a_trajectory_with_no_group_is_an_error(self) -> None:
        records = independent(4)
        base = records[1]
        records[1] = replace(
            base, provenance=replace(base.provenance, repository=None, incident=None)
        )
        with self.assertRaises(SplitError) as raised:
            split_records(records, seed=1, held_out_fraction=0.25)
        self.assertIn("traj-1", str(raised.exception))


class LeakCheckerTests(unittest.TestCase):
    def test_a_shared_repository_is_reported(self) -> None:
        leaks = find_leaks(
            {
                TRAIN: [trajectory(1, "repo-a", "incident-1")],
                HELD_OUT: [trajectory(2, "repo-a", "incident-2")],
            }
        )
        self.assertEqual(leaks, [Leak("repository", "repo-a", (HELD_OUT, TRAIN))])

    def test_a_shared_incident_is_reported(self) -> None:
        leaks = find_leaks(
            {
                TRAIN: [trajectory(1, "repo-a", "incident-1")],
                VALIDATION: [trajectory(2, "repo-b", "incident-1")],
            }
        )
        self.assertEqual(leaks, [Leak("incident", "incident-1", (TRAIN, VALIDATION))])

    def test_a_clean_split_has_no_leak(self) -> None:
        self.assertEqual(
            find_leaks(
                {
                    TRAIN: [trajectory(1, "repo-a", "incident-1")],
                    HELD_OUT: [trajectory(2, "repo-b", "incident-2")],
                }
            ),
            [],
        )

    def test_all_leaks_are_reported_in_a_stable_order(self) -> None:
        leaks = find_leaks(
            {
                TRAIN: [
                    trajectory(1, "repo-b", "incident-2"),
                    trajectory(2, "repo-a", "incident-1"),
                ],
                HELD_OUT: [trajectory(3, "repo-a", "incident-2")],
            }
        )
        self.assertEqual(
            [(leak.kind, leak.id) for leak in leaks],
            [("incident", "incident-2"), ("repository", "repo-a")],
        )

    def test_the_same_group_twice_in_one_split_is_not_a_leak(self) -> None:
        self.assertEqual(
            find_leaks(
                {
                    TRAIN: [
                        trajectory(1, "repo-a", "incident-1"),
                        trajectory(2, "repo-a", "incident-1"),
                    ]
                }
            ),
            [],
        )

    def test_a_splitter_that_ignored_incidents_would_be_caught(self) -> None:
        records = [
            trajectory(1, "repo-a", "incident-1"),
            trajectory(2, "repo-b", "incident-1"),
        ]
        by_repository_only = {
            TRAIN: [records[0]],
            HELD_OUT: [records[1]],
        }
        self.assertEqual(
            [(leak.kind, leak.id) for leak in find_leaks(by_repository_only)],
            [("incident", "incident-1")],
        )


if __name__ == "__main__":
    unittest.main()
