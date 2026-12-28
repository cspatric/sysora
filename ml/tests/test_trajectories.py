import copy
import datetime
import io
import json
import tempfile
import unittest
from collections.abc import Callable
from pathlib import Path
from typing import Any

from sysora_ml.trajectories import (
    DEFAULT_LIMITS,
    Limits,
    RecordError,
    dumps,
    parse_record,
    read_records,
    scan_file,
    scan_stream,
    to_document,
    write_records,
)
from sysora_ml.trajectories.reader import Parsed, Rejected
from sysora_ml.trajectories.record import Message, Observation, ToolCall
from test_trajectories_builders import dataset_documents, digest, document, record

FIXTURE = Path(__file__).parent / "fixtures" / "trajectories" / "dataset.jsonl"


def reject(changes: dict[str, Any], limits: Limits = DEFAULT_LIMITS) -> str:
    with_changes = document()
    for path, value in changes.items():
        target: Any = with_changes
        *parents, last = path.split(".")
        for part in parents:
            target = target[int(part)] if part.isdigit() else target[part]
        if isinstance(target, list):
            target[int(last)] = value
        else:
            target[last] = value
    try:
        parse_record(with_changes, limits, 7)
    except RecordError as error:
        assert error.line == 7
        return str(error)
    raise AssertionError(f"{changes} was accepted")


def lines_of(*items: str | bytes) -> io.BytesIO:
    data = b"".join(item if isinstance(item, bytes) else item.encode("utf-8") for item in items)
    return io.BytesIO(data)


def outcomes_of(stream: io.BytesIO, limits: Limits = DEFAULT_LIMITS) -> list[Parsed | Rejected]:
    return list(scan_stream(stream, limits))


class ParseTests(unittest.TestCase):
    def test_a_record_keeps_everything_it_was_given(self) -> None:
        found = record()
        self.assertEqual(found.id, "traj-1")
        self.assertEqual(found.identity.role, "coder")
        self.assertEqual(found.identity.seed, 7)
        kinds = [type(event) for event in found.events]
        self.assertEqual(kinds[:3], [Message, Message, ToolCall])
        self.assertIn(Observation, kinds)
        call = next(event for event in found.events if isinstance(event, ToolCall))
        self.assertEqual(call.arguments, {"path": "src/parser.py"})
        self.assertEqual(found.outputs.final_answer, "The parser now strips each field.")
        self.assertEqual(len(found.outputs.patches), 1)
        self.assertEqual(found.outcomes.tests_after.passed if found.outcomes.tests_after else -1, 4)
        self.assertTrue(found.outcomes.verified)
        self.assertEqual(found.cost.wall_seconds, 4.5)
        self.assertEqual(
            found.provenance.repository.id if found.provenance.repository else "", "repo-a"
        )
        self.assertEqual(found.provenance.producer.terms, "operator-own")
        self.assertTrue(found.redaction.applied)

    def test_writing_and_reading_again_changes_nothing(self) -> None:
        original = record(created_at="2026-12-18T10:00:00+02:00", regression=None)
        again = parse_record(json.loads(dumps(original)), DEFAULT_LIMITS)
        self.assertEqual(again, original)
        self.assertEqual(dumps(again), dumps(original))
        self.assertEqual(to_document(original)["identity"]["created_at"], "2026-12-18T08:00:00Z")

    def test_the_committed_dataset_is_canonical_and_matches_its_builder(self) -> None:
        text = FIXTURE.read_text(encoding="utf-8")
        expected = [dumps(parse_record(item, DEFAULT_LIMITS)) for item in dataset_documents()]
        self.assertEqual(text.splitlines(), expected)
        self.assertEqual(len(read_records(FIXTURE)), 6)

    def test_null_stands_for_a_missing_optional_value(self) -> None:
        item = document()
        item["identity"]["seed"] = None
        item["outcomes"]["regression"] = None
        item["outcomes"]["tests_before"] = None
        found = parse_record(item, DEFAULT_LIMITS)
        self.assertIsNone(found.identity.seed)
        self.assertIsNone(found.outcomes.regression)
        self.assertIsNone(found.outcomes.tests_before)
        item["outcomes"]["verified"] = None
        self.assertIn("outcomes.verified is required", str(self.parse_error(item)))

    def parse_error(self, item: dict[str, Any]) -> RecordError:
        with self.assertRaises(RecordError) as raised:
            parse_record(item, DEFAULT_LIMITS)
        return raised.exception

    def test_unknown_keys_are_rejected_at_every_level(self) -> None:
        places: dict[str, Callable[[dict[str, Any]], dict[str, Any]]] = {
            "extra": lambda item: item,
            "identity.extra": lambda item: item["identity"],
            "events[0].extra": lambda item: item["events"][0],
            "events[2].extra": lambda item: item["events"][2],
            "events[4].extra": lambda item: item["events"][4],
            "events[3].extra": lambda item: item["events"][3],
            "outputs.extra": lambda item: item["outputs"],
            "outputs.patches[0].extra": lambda item: item["outputs"]["patches"][0],
            "outcomes.extra": lambda item: item["outcomes"],
            "outcomes.tests_after.extra": lambda item: item["outcomes"]["tests_after"],
            "cost.extra": lambda item: item["cost"],
            "provenance.extra": lambda item: item["provenance"],
            "provenance.repository.extra": lambda item: item["provenance"]["repository"],
            "provenance.producer.extra": lambda item: item["provenance"]["producer"],
            "redaction.extra": lambda item: item["redaction"],
        }
        for name, locate in places.items():
            item = document()
            locate(item)["extra"] = 1
            self.assertIn(f"{name} is not a known key", str(self.parse_error(item)), name)

    def test_the_error_of_an_event_names_its_position(self) -> None:
        item = document()
        item["events"][1]["role"] = "robot"
        self.assertIn(
            "events[1].role must be one of system, user, assistant, tool",
            str(self.parse_error(item)),
        )

    def test_every_required_field_is_named(self) -> None:
        for section, key in (
            ("identity", "role"),
            ("identity", "tool_catalog_hash"),
            ("outcomes", "verifier_verdict"),
            ("outcomes", "human_acceptance"),
            ("cost", "wall_seconds"),
            ("provenance", "producer"),
        ):
            item = document()
            del item[section][key]
            self.assertIn(f"{section}.{key} is required", str(self.parse_error(item)), key)
        item = document()
        del item["events"]
        self.assertIn("events is required", str(self.parse_error(item)))
        item = document()
        item["events"] = []
        self.assertIn("events needs at least one event", str(self.parse_error(item)))

    def test_enumerations_are_closed(self) -> None:
        for path, value, expected in (
            ("identity.role", "wizard", "identity.role must be one of reasoner, coder, verifier"),
            ("outcomes.verifier_verdict", "maybe", "outcomes.verifier_verdict must be one of"),
            ("outcomes.human_acceptance", "shrug", "outcomes.human_acceptance must be one of"),
            ("provenance.producer.terms", "free", "provenance.producer.terms must be one of"),
            (
                "provenance.incident.source",
                "dream",
                "provenance.incident.source must be one of lab, real, synthetic",
            ),
            ("events.3.decision", "maybe", "events[3].decision must be one of"),
        ):
            self.assertIn(expected, reject({path: value}), path)

    def test_the_schema_must_be_the_one_this_reader_knows(self) -> None:
        self.assertEqual(
            reject({"schema": 2}), "line 7: schema is 2, and this reader reads schema 1"
        )

    def test_identifiers_and_hashes_have_a_shape(self) -> None:
        self.assertIn("id must be a plain name", reject({"id": "has space"}))
        self.assertIn(
            "identity.tool_catalog_hash must be 64 lowercase hex digits",
            reject({"identity.tool_catalog_hash": "ABC"}),
        )
        self.assertIn("events[2].name must be a tool name", reject({"events.2.name": "bad name"}))
        self.assertIn(
            "events[4].sha256 must be 64 lowercase hex digits", reject({"events.4.sha256": "zz"})
        )

    def test_a_time_needs_a_zone(self) -> None:
        self.assertIn(
            "identity.created_at must be an ISO 8601 time with a zone",
            reject({"identity.created_at": "2026-12-18T10:00:00"}),
        )
        self.assertIn(
            "identity.created_at must be an ISO 8601 time with a zone",
            reject({"identity.created_at": "yesterday"}),
        )
        found = record(created_at="2026-12-18T10:00:00Z")
        self.assertEqual(
            found.identity.created_at, datetime.datetime(2026, 12, 18, 10, tzinfo=datetime.UTC)
        )

    def test_counts_are_not_negative_and_booleans_are_not_numbers(self) -> None:
        self.assertIn("cost.input_tokens must be from 0 to", reject({"cost.input_tokens": -1}))
        self.assertIn("cost.tool_calls must be an integer", reject({"cost.tool_calls": True}))
        self.assertIn("cost.wall_seconds must be at least 0.0", reject({"cost.wall_seconds": -0.5}))
        self.assertIn("outcomes.verified must be true or false", reject({"outcomes.verified": 1}))

    def test_an_event_must_follow_the_calls_it_refers_to(self) -> None:
        item = document()
        item["events"][2]["id"] = "call-0"
        found = str(self.parse_error(item))
        self.assertIn("events[3] refers to the tool call 'call-1', which has not been made", found)
        self.assertIn("events[4] refers to the tool call 'call-1', which has not been made", found)

    def test_a_tool_call_id_cannot_repeat(self) -> None:
        item = document()
        item["events"].insert(3, copy.deepcopy(item["events"][2]))
        self.assertIn("events[3] repeats the tool call id 'call-1'", str(self.parse_error(item)))

    def test_outcomes_cannot_contradict_themselves(self) -> None:
        self.assertIn(
            "outcomes.verified needs a verifier_verdict of accept or reject",
            reject({"outcomes.verifier_verdict": "inconclusive"}),
        )
        self.assertIn(
            "outcomes accept a trajectory that has a regression",
            reject({"outcomes.regression": True}),
        )
        self.assertIn(
            "outcomes accept a trajectory whose patch did not apply",
            reject({"outcomes.patch_applied": False}),
        )
        found = record(verdict="inconclusive", verified=False)
        self.assertFalse(found.outcomes.verified)

    def test_a_trajectory_needs_a_repository_or_an_incident(self) -> None:
        item = document(repository=None, incident=None)
        self.assertIn("provenance needs a repository or an incident", str(self.parse_error(item)))
        self.assertIsNone(record(repository=None).provenance.repository)
        self.assertIsNone(record(incident=None).provenance.incident)

    def test_a_missing_redaction_note_means_it_was_not_applied(self) -> None:
        item = document()
        del item["redaction"]
        found = parse_record(item, DEFAULT_LIMITS)
        self.assertFalse(found.redaction.applied)
        self.assertEqual(found.redaction.replacements, {})

    def test_the_license_must_look_like_one(self) -> None:
        self.assertIn(
            "provenance.repository.license must be an SPDX expression or LicenseRef-*",
            reject({"provenance.repository.license": "do what you like"}),
        )

    def test_a_document_that_is_not_an_object_is_refused(self) -> None:
        with self.assertRaises(RecordError) as raised:
            parse_record([1, 2], DEFAULT_LIMITS, 3)
        self.assertEqual(str(raised.exception).split(":")[0], "line 3")


class BoundTests(unittest.TestCase):
    def test_a_field_cannot_be_longer_than_the_limit(self) -> None:
        small = Limits(max_field_length=20)
        message = reject({"events.1.content": "x" * 21}, small)
        self.assertIn("events[1].content is longer than 20 characters", message)

    def test_an_excerpt_has_its_own_bound(self) -> None:
        small = Limits(max_excerpt_length=10)
        self.assertIn("events[4].excerpt is longer than 10 characters", reject({}, small))

    def test_an_event_count_above_the_limit_is_refused(self) -> None:
        self.assertIn("events has more than 3 entries", reject({}, Limits(max_events=3)))

    def test_patches_and_reports_are_bounded(self) -> None:
        item = document()
        item["outputs"]["patches"] = [{"diff": "x"}] * 3
        with self.assertRaises(RecordError) as raised:
            parse_record(item, Limits(max_patches=2))
        self.assertIn("outputs.patches has more than 2 entries", str(raised.exception))

    def test_arguments_are_bounded_in_depth_and_size(self) -> None:
        nested: Any = {"leaf": 1}
        for _ in range(20):
            nested = {"next": nested}
        self.assertIn(
            "events[2].arguments nests deeper than 12 levels",
            reject({"events.2.arguments": nested}),
        )
        wide = {f"key-{index}": index for index in range(50)}
        self.assertIn(
            "events[2].arguments holds more than 10 values",
            reject({"events.2.arguments": wide}, Limits(max_json_nodes=10)),
        )
        self.assertIn(
            "events[2].arguments holds a string longer than 5 characters",
            reject({"events.2.arguments": {"a": "too long"}}, Limits(max_field_length=5)),
        )

    def test_arguments_must_be_an_object_of_json_values(self) -> None:
        self.assertIn("events[2].arguments must be an object", reject({"events.2.arguments": [1]}))
        self.assertIn(
            "events[2].arguments holds a key that is not a short string",
            reject({"events.2.arguments": {"k" * 300: 1}}),
        )
        item = document()
        item["events"][2]["arguments"] = {"a": [1, 2.5, None, True, {"b": "c"}]}
        call = parse_record(item, DEFAULT_LIMITS).events[2]
        assert isinstance(call, ToolCall)
        self.assertEqual(call.arguments["a"], [1, 2.5, None, True, {"b": "c"}])

    def test_limits_must_be_positive(self) -> None:
        with self.assertRaises(ValueError):
            Limits(max_events=0)


class ReaderTests(unittest.TestCase):
    def good(self, identifier: str = "traj-1") -> str:
        return dumps(record(identifier)) + "\n"

    def test_a_line_longer_than_the_limit_is_named_and_the_rest_is_still_read(self) -> None:
        limits = Limits(max_line_bytes=len(self.good("traj-1")) + 10)
        long_line = self.good("traj-2")[:-1] + " " * 200 + "\n"
        found = outcomes_of(lines_of(self.good("traj-1"), long_line, self.good("traj-3")), limits)
        self.assertEqual([type(item) for item in found], [Parsed, Rejected, Parsed])
        rejected = found[1]
        assert isinstance(rejected, Rejected)
        self.assertEqual(rejected.line, 2)
        self.assertEqual(
            str(rejected.error), f"line 2: is longer than {limits.max_line_bytes} bytes"
        )

    def test_a_line_exactly_at_the_limit_is_accepted(self) -> None:
        line = self.good()
        limits = Limits(max_line_bytes=len(line) - 1)
        self.assertIsInstance(outcomes_of(lines_of(line), limits)[0], Parsed)
        smaller = Limits(max_line_bytes=len(line) - 2)
        self.assertIsInstance(outcomes_of(lines_of(line), smaller)[0], Rejected)

    def test_an_endless_line_does_not_fill_the_memory(self) -> None:
        huge = b"x" * 3_000_000 + b"\n" + self.good().encode()
        found = outcomes_of(io.BytesIO(huge), Limits(max_line_bytes=5000))
        self.assertEqual(len(found), 2)
        self.assertIsInstance(found[0], Rejected)
        self.assertIsInstance(found[1], Parsed)

    def test_errors_name_the_line_among_blank_lines(self) -> None:
        found = outcomes_of(lines_of(self.good(), "\n", "   \n", "not json\n", self.good("traj-2")))
        self.assertEqual([item.line for item in found], [1, 4, 5])
        rejected = found[1]
        assert isinstance(rejected, Rejected)
        self.assertEqual(rejected.error.line, 4)
        self.assertTrue(str(rejected.error).startswith("line 4: is not valid JSON"))

    def test_the_last_line_needs_no_newline_and_crlf_is_fine(self) -> None:
        found = outcomes_of(
            lines_of(self.good("traj-1").replace("\n", "\r\n"), self.good("traj-2").rstrip("\n"))
        )
        self.assertEqual([type(item) for item in found], [Parsed, Parsed])

    def test_a_torn_last_line_is_rejected_and_not_ignored(self) -> None:
        found = outcomes_of(lines_of(self.good("traj-1"), self.good("traj-2")[:-30]))
        self.assertIsInstance(found[1], Rejected)

    def test_bytes_that_are_not_utf8_are_rejected(self) -> None:
        found = outcomes_of(lines_of(b'{"a": "\xff"}\n'))
        assert isinstance(found[0], Rejected)
        self.assertEqual(str(found[0].error), "line 1: is not valid UTF-8")

    def test_a_repeated_key_is_rejected_and_not_resolved_silently(self) -> None:
        line = self.good().replace('"schema":1', '"schema":1,"schema":1', 1)
        found = outcomes_of(lines_of(line))
        assert isinstance(found[0], Rejected)
        self.assertEqual(str(found[0].error), "line 1: repeats a key in one object")

    def test_constants_that_json_does_not_have_are_rejected(self) -> None:
        for constant in ("NaN", "Infinity", "-Infinity"):
            line = self.good().replace('"wall_seconds":4.5', f'"wall_seconds":{constant}')
            found = outcomes_of(lines_of(line))
            assert isinstance(found[0], Rejected)
            self.assertIn("the constant", str(found[0].error))

    def test_a_line_that_is_not_an_object_is_rejected(self) -> None:
        found = outcomes_of(lines_of("[1, 2]\n", '"text"\n', "7\n"))
        self.assertEqual([type(item) for item in found], [Rejected] * 3)
        assert isinstance(found[0], Rejected)
        self.assertIn("must be a table", found[0].error.reason)

    def test_nesting_that_would_exhaust_the_stack_is_rejected(self) -> None:
        deep = "[" * 100_000 + "]" * 100_000
        found = outcomes_of(lines_of(deep + "\n"), Limits(max_line_bytes=300_000))
        assert isinstance(found[0], Rejected)
        self.assertEqual(str(found[0].error), "line 1: nests too deeply")

    def test_a_repeated_trajectory_id_is_rejected(self) -> None:
        found = outcomes_of(lines_of(self.good(), self.good()))
        assert isinstance(found[1], Rejected)
        self.assertEqual(str(found[1].error), "line 2: repeats the trajectory id 'traj-1'")

    def test_reading_a_file_stops_at_the_first_problem_with_its_line(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "set.jsonl"
            path.write_text(self.good() + '{"schema": 1}\n', encoding="utf-8")
            with self.assertRaises(RecordError) as raised:
                read_records(path)
            self.assertEqual(raised.exception.line, 2)
            self.assertEqual(len(list(scan_file(path))), 2)

    def test_the_number_of_records_is_bounded(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "set.jsonl"
            path.write_text(self.good("traj-1") + self.good("traj-2"), encoding="utf-8")
            with self.assertRaises(RecordError) as raised:
                read_records(path, Limits(max_records=1))
            self.assertIn("past the limit of 1 records", str(raised.exception))

    def test_written_files_read_back_the_same(self) -> None:
        records = [record(f"traj-{number}") for number in range(3)]
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "set.jsonl"
            self.assertEqual(write_records(path, records), 3)
            self.assertEqual(read_records(path), records)
            self.assertEqual(path.read_text(encoding="utf-8").count("\n"), 3)

    def test_the_hash_helper_matches_sha256(self) -> None:
        self.assertEqual(
            digest("a"), "ca978112ca1bbdcafac231b39a23dc4da786eff8147c4e72b9807785afee48bb"
        )


if __name__ == "__main__":
    unittest.main()
