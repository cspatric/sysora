import unittest

from sysora_ml.training.alarms import summarize_alarms
from sysora_ml.training.dataset import Example

INTERVAL = 1_000
HOUR = 3_600_000


def rounds(
    labels: list[bool], flags: list[bool], run: str = "run", start: int = 0
) -> tuple[list[Example], list[float]]:
    examples = [
        Example(run, start + index * INTERVAL, ((0.0,),), label)
        for index, label in enumerate(labels)
    ]
    return examples, [1.0 if flag else 0.0 for flag in flags]


class AlarmTests(unittest.TestCase):
    def test_an_alarm_needs_two_rounds_in_a_row(self) -> None:
        flags = [False, True, False, True, True, False, False, False, False, True]
        examples, scores = rounds([False] * 10, flags)
        summary = summarize_alarms(examples, scores, 0.5, INTERVAL)
        self.assertEqual((summary.episodes, summary.false_episodes), (1, 1))
        self.assertAlmostEqual(summary.negative_hours, 10 * INTERVAL / HOUR)
        self.assertAlmostEqual(summary.false_episodes_per_hour or 0.0, 1 / (10 * INTERVAL / HOUR))

    def test_one_quiet_round_does_not_end_an_alarm(self) -> None:
        flags = [True, True, False, True, False, False, False, False, True, True]
        examples, scores = rounds([False] * 10, flags)
        summary = summarize_alarms(examples, scores, 0.5, INTERVAL)
        self.assertEqual(summary.episodes, 2)

    def test_an_event_is_detected_when_an_alarm_overlaps_it(self) -> None:
        labels = [False, False, True, True, True, False, False, True, True, False]
        flags = [False, False, False, True, True, False, False, False, False, False]
        examples, scores = rounds(labels, flags)
        summary = summarize_alarms(examples, scores, 0.5, INTERVAL)
        self.assertEqual((summary.events, summary.detected_events), (2, 1))
        self.assertEqual(summary.detection_rate, 0.5)
        self.assertEqual(summary.median_delay_seconds, 2.0)
        self.assertEqual((summary.episodes, summary.false_episodes), (1, 0))

    def test_an_alarm_that_was_already_on_counts_with_no_delay(self) -> None:
        examples, scores = rounds([False, False, True, True], [True] * 4)
        summary = summarize_alarms(examples, scores, 0.5, INTERVAL)
        self.assertEqual((summary.events, summary.detected_events), (1, 1))
        self.assertEqual(summary.median_delay_seconds, 0.0)
        self.assertEqual(summary.false_episodes, 0)

    def test_a_gap_splits_a_stretch_of_positives_in_two_events(self) -> None:
        first, scores_first = rounds([True, True], [False, False])
        second, scores_second = rounds([True, True], [False, False], start=5_000)
        summary = summarize_alarms(first + second, scores_first + scores_second, 0.5, INTERVAL)
        self.assertEqual(summary.events, 2)
        self.assertEqual(summary.detected_events, 0)
        self.assertIsNone(summary.median_delay_seconds)

    def test_each_run_starts_with_a_quiet_alarm(self) -> None:
        first, scores_first = rounds([False, False], [False, True], run="a")
        second, scores_second = rounds([False, False], [True, False], run="b")
        summary = summarize_alarms(first + second, scores_first + scores_second, 0.5, INTERVAL)
        self.assertEqual(summary.episodes, 0)

    def test_nothing_to_summarize_has_no_rates(self) -> None:
        summary = summarize_alarms([], [], 0.5, INTERVAL)
        self.assertEqual((summary.episodes, summary.events), (0, 0))
        self.assertIsNone(summary.false_episodes_per_hour)
        self.assertIsNone(summary.detection_rate)

    def test_every_example_needs_a_score(self) -> None:
        examples, _ = rounds([False, False], [False, False])
        with self.assertRaises(ValueError):
            summarize_alarms(examples, [0.0], 0.5, INTERVAL)


if __name__ == "__main__":
    unittest.main()
