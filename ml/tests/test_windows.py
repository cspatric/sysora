import math
import unittest

from sysora_ml.evaluation import Interruption, Series, Tick
from sysora_ml.evaluation.trace import labels_of
from sysora_ml.training.windows import FeatureKey, WindowError, replay_windows

INTERVAL = 1_000
A = Series(0, "a", "ratio", "gauge", ())
B = Series(1, "b", "ratio", "gauge", labels_of({"resource": "memory"}))
B_OTHER = Series(2, "b", "ratio", "gauge", labels_of({"resource": "cpu"}))
FEATURE_A = FeatureKey.of("a")
FEATURE_B = FeatureKey.of("b", {"resource": "memory"})


def tick(second: int, values: dict[Series, float], *cut: Series) -> Tick:
    interruptions = tuple(Interruption(item.metric, item.labels, "counter_reset") for item in cut)
    return Tick(at=second * 1_000, values=values, interruptions=interruptions)


def windows(
    ticks: list[Tick], features: list[FeatureKey], size: int, interval: int = INTERVAL
) -> dict[int, list[list[float]]]:
    found = replay_windows(ticks, features, window=size, interval_ms=interval)
    return {item.at // 1_000: [list(values) for values in item.windows] for item in found}


class ReplayWindowsTests(unittest.TestCase):
    def test_a_window_holds_the_newest_points_from_oldest_to_newest(self) -> None:
        ticks = [tick(second, {A: float(second)}) for second in range(1, 6)]
        self.assertEqual(
            windows(ticks, [FEATURE_A], 3),
            {3: [[1.0, 2.0, 3.0]], 4: [[2.0, 3.0, 4.0]], 5: [[3.0, 4.0, 5.0]]},
        )

    def test_nothing_is_produced_until_every_feature_has_a_full_window(self) -> None:
        ticks = [tick(1, {A: 1.0}), tick(2, {A: 2.0, B: 20.0}), tick(3, {A: 3.0, B: 30.0})]
        self.assertEqual(
            windows(ticks, [FEATURE_A, FEATURE_B], 2),
            {3: [[2.0, 3.0], [20.0, 30.0]]},
        )

    def test_the_features_keep_the_order_they_were_given(self) -> None:
        ticks = [tick(second, {A: float(second), B: -float(second)}) for second in (1, 2)]
        found = windows(ticks, [FEATURE_B, FEATURE_A], 2)
        self.assertEqual(found[2], [[-1.0, -2.0], [1.0, 2.0]])

    def test_a_feature_matches_the_complete_set_of_labels_only(self) -> None:
        ticks = [tick(second, {B: 1.0, B_OTHER: 99.0}) for second in (1, 2)]
        self.assertEqual(windows(ticks, [FEATURE_B], 2), {2: [[1.0, 1.0]]})
        self.assertEqual(windows(ticks, [FeatureKey.of("b")], 2), {})

    def test_an_interruption_starts_a_new_segment(self) -> None:
        ticks = [
            tick(1, {A: 1.0}),
            tick(2, {A: 2.0}),
            tick(3, {A: 3.0}),
            tick(4, {A: 4.0}, A),
            tick(5, {A: 5.0}),
            tick(6, {A: 6.0}),
        ]
        self.assertEqual(
            windows(ticks, [FEATURE_A], 2),
            {2: [[1.0, 2.0]], 3: [[2.0, 3.0]], 5: [[4.0, 5.0]], 6: [[5.0, 6.0]]},
        )

    def test_an_interruption_of_another_series_changes_nothing(self) -> None:
        ticks = [tick(1, {A: 1.0}), tick(2, {A: 2.0}, B)]
        self.assertEqual(windows(ticks, [FEATURE_A], 2), {2: [[1.0, 2.0]]})

    def test_a_series_that_missed_one_round_is_still_fresh(self) -> None:
        ticks = [tick(1, {A: 1.0}), tick(2, {A: 2.0}), tick(3, {}), tick(4, {})]
        self.assertEqual(windows(ticks, [FEATURE_A], 2), {2: [[1.0, 2.0]], 3: [[1.0, 2.0]]})

    def test_a_series_that_returns_after_a_gap_resumes_without_an_interruption(self) -> None:
        ticks = [tick(1, {A: 1.0}), tick(2, {A: 2.0}), tick(3, {}), tick(4, {}), tick(5, {A: 5.0})]
        found = windows(ticks, [FEATURE_A], 2)
        self.assertNotIn(4, found)
        self.assertEqual(found[5], [[2.0, 5.0]])

    def test_a_value_that_is_not_finite_is_never_stored(self) -> None:
        ticks = [tick(1, {A: 1.0}), tick(2, {A: math.nan}), tick(3, {A: 3.0})]
        self.assertEqual(windows(ticks, [FEATURE_A], 2), {3: [[1.0, 3.0]]})

    def test_a_small_step_back_in_time_is_dropped(self) -> None:
        ticks = [
            Tick(at=2_000, values={A: 2.0}),
            Tick(at=3_000, values={A: 3.0}),
            Tick(at=2_500, values={A: 9.0}),
            Tick(at=4_000, values={A: 4.0}),
        ]
        found = list(replay_windows(ticks, [FEATURE_A], window=2, interval_ms=INTERVAL))
        self.assertEqual((found[-1].at, found[-1].windows), (4_000, ((3.0, 4.0),)))

    def test_a_large_step_back_in_time_starts_a_new_segment(self) -> None:
        ticks = [
            Tick(at=10_000, values={A: 1.0}),
            Tick(at=11_000, values={A: 2.0}),
            Tick(at=5_000, values={A: 3.0}),
            Tick(at=6_000, values={A: 4.0}),
        ]
        found = list(replay_windows(ticks, [FEATURE_A], window=2, interval_ms=INTERVAL))
        self.assertEqual([item.at for item in found], [11_000, 6_000])
        self.assertEqual(found[-1].windows, ((3.0, 4.0),))

    def test_the_freshness_bound_follows_the_interval_of_the_trace(self) -> None:
        ticks = [
            Tick(at=0, values={A: 1.0}),
            Tick(at=5_000, values={A: 2.0}),
            Tick(at=15_000, values={}),
        ]

        def rounds(interval: int) -> list[int]:
            found = replay_windows(ticks, [FEATURE_A], window=2, interval_ms=interval)
            return [item.at for item in found]

        self.assertEqual(rounds(5_000), [5_000])
        self.assertEqual(rounds(10_000), [5_000, 15_000])

    def test_a_window_longer_than_the_store_is_refused(self) -> None:
        with self.assertRaisesRegex(WindowError, "could never run"):
            list(replay_windows([], [FEATURE_A], window=400, interval_ms=INTERVAL))

    def test_a_window_of_the_store_size_is_accepted(self) -> None:
        self.assertEqual(
            list(replay_windows([], [FEATURE_A], window=360, interval_ms=INTERVAL)), []
        )

    def test_a_window_needs_at_least_one_point(self) -> None:
        with self.assertRaises(WindowError):
            list(replay_windows([], [FEATURE_A], window=0, interval_ms=INTERVAL))

    def test_the_interval_must_be_positive(self) -> None:
        with self.assertRaises(WindowError):
            list(replay_windows([], [FEATURE_A], window=2, interval_ms=0))

    def test_at_least_one_feature_is_needed(self) -> None:
        with self.assertRaises(WindowError):
            list(replay_windows([], [], window=2, interval_ms=INTERVAL))

    def test_a_feature_cannot_be_listed_twice(self) -> None:
        with self.assertRaisesRegex(WindowError, "twice"):
            list(replay_windows([], [FEATURE_A, FEATURE_A], window=2, interval_ms=INTERVAL))

    def test_a_feature_renders_like_a_series(self) -> None:
        self.assertEqual(FEATURE_A.render(), "a")
        self.assertEqual(FEATURE_B.render(), 'b{resource="memory"}')


if __name__ == "__main__":
    unittest.main()
