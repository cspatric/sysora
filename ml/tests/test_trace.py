import io
import json
import tempfile
import unittest
from pathlib import Path

from sysora_ml.evaluation import TraceError, TraceReader, load_trace

GOLDEN = Path(__file__).resolve().parents[2] / "crates/agent/tests/fixtures/trace-v1.jsonl"

HEADER = (
    '{"trace":"header","schema":1,"version":"0.1.0","boot_id":"b","started_at":1000,'
    '"interval_ms":10000,"resource":{}}\n'
)
SERIES = (
    '{"trace":"series","id":0,"metric":"mem.used_percent","unit":"percent",'
    '"kind":"gauge","labels":{}}\n'
)


def read(text: str) -> tuple[list[float], bool]:
    reader = TraceReader(io.StringIO(text))
    values = [value for tick in reader for value in tick.values.values()]
    return values, reader.truncated


class GoldenTraceTests(unittest.TestCase):
    def test_the_trace_written_by_the_rust_agent_is_read(self) -> None:
        trace = load_trace(GOLDEN)
        self.assertEqual(trace.header.schema, 1)
        self.assertEqual(trace.header.boot_id, "boot-golden")
        self.assertEqual(trace.header.interval_ms, 10_000)
        self.assertEqual(trace.header.resource, {"host.name": "node-1"})
        self.assertEqual(len(trace.ticks), 3)
        self.assertFalse(trace.truncated)
        self.assertEqual(trace.duration_ms, 20_000)

    def test_series_carry_their_unit_kind_and_labels(self) -> None:
        trace = load_trace(GOLDEN)
        by_name = {series.metric: series for series in trace.ticks[0].values}
        self.assertEqual(by_name["mem.used_percent"].unit, "percent")
        self.assertFalse(by_name["mem.used_percent"].is_counter)
        counter = by_name["net.rx_bytes_total"]
        self.assertTrue(counter.is_counter)
        self.assertEqual(counter.labels, (("device", "eth0"),))
        self.assertEqual(counter.render(), 'net.rx_bytes_total{device="eth0"}')
        self.assertEqual(by_name["mem.used_percent"].render(), "mem.used_percent")

    def test_values_and_the_counter_reset_are_read_back(self) -> None:
        trace = load_trace(GOLDEN)
        names = {series.metric: value for series, value in trace.ticks[2].values.items()}
        self.assertEqual(
            names, {"mem.used_percent": 42.5, "fs.used_percent": 71.5, "net.rx_bytes_total": 300.0}
        )
        self.assertEqual(trace.ticks[0].interruptions, ())
        (reset,) = trace.ticks[2].interruptions
        self.assertEqual(reset.metric, "net.rx_bytes_total")
        self.assertEqual(reset.reason, "counter_reset")
        self.assertEqual(reset.labels, (("device", "eth0"),))


class MalformedTraceTests(unittest.TestCase):
    def test_an_empty_file_is_refused(self) -> None:
        with self.assertRaises(TraceError):
            TraceReader(io.StringIO(""))

    def test_the_first_line_must_be_the_header(self) -> None:
        with self.assertRaises(TraceError):
            TraceReader(io.StringIO(SERIES))

    def test_an_unknown_schema_is_refused(self) -> None:
        with self.assertRaises(TraceError):
            TraceReader(io.StringIO(HEADER.replace('"schema":1', '"schema":9')))

    def test_a_repeated_header_is_an_error(self) -> None:
        with self.assertRaises(TraceError):
            read(HEADER + HEADER)

    def test_a_tick_with_an_undeclared_series_is_an_error(self) -> None:
        with self.assertRaises(TraceError):
            read(HEADER + '{"trace":"tick","at":1000,"values":[[7,1.0]]}\n')

    def test_a_bad_line_in_the_middle_is_an_error(self) -> None:
        with self.assertRaises(TraceError):
            read(HEADER + SERIES + "not json\n" + '{"trace":"tick","at":1,"values":[[0,1.0]]}\n')

    def test_an_unknown_line_kind_is_an_error(self) -> None:
        with self.assertRaises(TraceError):
            read(HEADER + '{"trace":"mystery"}\n')

    def test_a_torn_last_line_is_tolerated_and_reported(self) -> None:
        text = (
            HEADER
            + SERIES
            + '{"trace":"tick","at":1,"values":[[0,1.5]]}\n{"trace":"tick","at":2,"val'
        )
        values, truncated = read(text)
        self.assertEqual(values, [1.5])
        self.assertTrue(truncated)

    def test_a_complete_trace_is_not_marked_truncated(self) -> None:
        values, truncated = read(HEADER + SERIES + '{"trace":"tick","at":1,"values":[[0,1.5]]}\n')
        self.assertEqual(values, [1.5])
        self.assertFalse(truncated)

    def test_a_series_may_be_declared_again_with_another_meaning(self) -> None:
        redeclared = SERIES.replace("mem.used_percent", "swap.used_percent")
        text = (
            HEADER
            + SERIES
            + '{"trace":"tick","at":1,"values":[[0,1.0]]}\n'
            + redeclared
            + '{"trace":"tick","at":2,"values":[[0,2.0]]}\n'
        )
        names = [next(iter(tick.values)).metric for tick in TraceReader(io.StringIO(text))]
        self.assertEqual(names, ["mem.used_percent", "swap.used_percent"])

    def test_a_trace_without_ticks_has_a_zero_duration(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "trace.jsonl"
            path.write_text(HEADER + SERIES, encoding="utf-8")
            trace = load_trace(path)
        self.assertEqual(trace.ticks, ())
        self.assertEqual(trace.duration_ms, 0)
        self.assertEqual(trace.start, 1000)

    def test_a_missing_file_is_an_os_error(self) -> None:
        with self.assertRaises(OSError):
            load_trace(Path("/nonexistent/trace.jsonl"))

    def test_the_header_fields_are_required(self) -> None:
        broken = json.loads(HEADER)
        del broken["boot_id"]
        with self.assertRaises(TraceError):
            TraceReader(io.StringIO(json.dumps(broken) + "\n"))
