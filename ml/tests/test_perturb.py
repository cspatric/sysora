import json
import tempfile
import unittest
from pathlib import Path

from sysora_ml.evaluation import EvaluationError, Interruption, Trace, load_trace
from sysora_ml.evaluation.perturb import (
    default_perturbations,
    drop_prefixes,
    dropout,
    stride,
)
from sysora_ml.evaluation.readings import ReadingStream
from sysora_ml.evaluation.trace_writer import trace_lines, write_trace
from tracekit import START, build, counter, gauge, random_trace


def values_of(trace: Trace) -> list[dict[str, float]]:
    return [
        {series.render(): value for series, value in tick.values.items()} for tick in trace.ticks
    ]


class WriterTests(unittest.TestCase):
    def test_a_written_trace_loads_back_equal(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            for seed in (0, 3, 9):
                trace = random_trace(seed)
                path = Path(directory) / f"{seed}.jsonl"
                write_trace(trace, path)
                self.assertEqual(load_trace(path), trace)

    def test_the_layout_follows_the_recording_format(self) -> None:
        interruption = Interruption("net.rx_bytes", (("interface", "eth0"),), "counter_reset")
        trace = build(
            {counter(labels=(("interface", "eth0"),)): [1.0, 2.5, 0.5]},
            interruptions={2: (interruption,)},
        )
        lines = [json.loads(line) for line in trace_lines(trace)]
        self.assertEqual(
            [line["trace"] for line in lines], ["header", "series", "tick", "tick", "tick"]
        )
        self.assertEqual(lines[0]["schema"], 1)
        self.assertEqual(lines[1]["labels"], {"interface": "eth0"})
        self.assertNotIn("interruptions", lines[2])
        self.assertEqual(
            lines[4]["interruptions"],
            [
                {
                    "metric": "net.rx_bytes",
                    "labels": {"interface": "eth0"},
                    "reason": "counter_reset",
                }
            ],
        )
        self.assertEqual(lines[3]["values"], [[0, 2.5]])

    def test_a_series_is_declared_just_before_its_first_value(self) -> None:
        trace = build({gauge("a.x", 0): [1.0, 1.0, 1.0], gauge("b.y", 1): [None, None, 2.0]})
        kinds = [json.loads(line)["trace"] for line in trace_lines(trace)]
        self.assertEqual(kinds, ["header", "series", "tick", "tick", "series", "tick"])

    def test_floats_keep_their_shortest_exact_form(self) -> None:
        trace = build({gauge(): [0.1, 1e-7, 123456789.123456789, 2.0 / 3.0]})
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "t.jsonl"
            write_trace(trace, path)
            self.assertEqual(values_of(load_trace(path)), values_of(trace))


class DropTests(unittest.TestCase):
    def test_a_collector_is_removed_with_its_interruptions(self) -> None:
        trace = random_trace(1)
        dropped = drop_prefixes(trace, ("net.", "disk."))
        metrics = {series.metric for tick in dropped.ticks for series in tick.values}
        self.assertEqual(
            metrics, {"mem.used_percent", "cpu.usage_percent", "load.avg1", "host.uptime_seconds"}
        )
        self.assertTrue(all(not tick.interruptions for tick in dropped.ticks))
        self.assertEqual([tick.at for tick in dropped.ticks], [tick.at for tick in trace.ticks])

    def test_a_prefix_is_required(self) -> None:
        with self.assertRaises(EvaluationError):
            drop_prefixes(random_trace(1), ())
        with self.assertRaises(EvaluationError):
            drop_prefixes(random_trace(1), ("",))


class DropoutTests(unittest.TestCase):
    def test_the_same_seed_gives_the_same_trace(self) -> None:
        trace = random_trace(2)
        self.assertEqual(dropout(trace, 0.3, 5), dropout(trace, 0.3, 5))
        self.assertNotEqual(dropout(trace, 0.3, 5), dropout(trace, 0.3, 6))

    def test_the_share_of_missing_values_is_close_to_the_asked_one(self) -> None:
        trace = random_trace(2, length=400)
        before = sum(len(tick.values) for tick in trace.ticks)
        after = sum(len(tick.values) for tick in dropout(trace, 0.3, 1).ticks)
        self.assertAlmostEqual(1 - after / before, 0.3, delta=0.04)

    def test_nothing_is_dropped_at_zero_and_interruptions_stay(self) -> None:
        trace = random_trace(2)
        self.assertEqual(dropout(trace, 0.0, 1), trace)
        kept = dropout(trace, 0.9, 1)
        self.assertEqual(
            [tick.interruptions for tick in kept.ticks],
            [tick.interruptions for tick in trace.ticks],
        )

    def test_a_share_outside_the_range_is_refused(self) -> None:
        for bad in (-0.1, 1.0, 2.0):
            with self.assertRaises(EvaluationError):
                dropout(random_trace(1), bad, 0)


class StrideTests(unittest.TestCase):
    def test_every_kth_tick_is_kept_and_the_interval_grows(self) -> None:
        trace = build({gauge(): [float(index) for index in range(10)]})
        cut = stride(trace, 3)
        self.assertEqual([tick.at - START for tick in cut.ticks], [0, 3_000, 6_000, 9_000])
        self.assertEqual(cut.header.interval_ms, 3_000)
        self.assertEqual(stride(trace, 1), trace)

    def test_an_interruption_in_a_dropped_tick_moves_to_the_next_kept_one(self) -> None:
        reset = Interruption("net.rx_bytes", (), "counter_reset")
        trace = build(
            {counter(): [float(index) for index in range(8)]}, interruptions={1: (reset,)}
        )
        cut = stride(trace, 4)
        self.assertEqual([len(tick.interruptions) for tick in cut.ticks], [0, 1])

    def test_a_counter_keeps_its_rate_because_rates_use_the_timestamps(self) -> None:
        trace = build({counter(): [1_000.0 * index for index in range(40)]})
        rates = {reading.value for reading in ReadingStream(stride(trace, 5))}
        self.assertEqual(rates, {1_000.0})

    def test_a_stride_below_one_is_refused(self) -> None:
        with self.assertRaises(EvaluationError):
            stride(random_trace(1), 0)


class CatalogTests(unittest.TestCase):
    def test_the_default_perturbations_are_named_and_deterministic(self) -> None:
        names = [item.name for item in default_perturbations(0)]
        self.assertEqual(len(names), len(set(names)))
        self.assertIn("collector unsupported: pressure", names)
        self.assertIn("missing data: 30% of the values", names)
        self.assertIn("budget cut: every 5th tick", names)
        trace = random_trace(4)
        first = [item.apply(trace) for item in default_perturbations(3)]
        second = [item.apply(trace) for item in default_perturbations(3)]
        self.assertEqual(first, second)
