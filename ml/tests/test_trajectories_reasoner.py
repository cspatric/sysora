import json
import unittest
from pathlib import Path

from sysora_ml.trajectories import (
    GatePolicy,
    Rejected,
    apply_gates,
    check_record,
    read_records,
    scan_file,
)
from sysora_ml.trajectories.record import ErrorEvent, Message, Observation, ToolCall

FIXTURE = (
    Path(__file__).resolve().parents[2]
    / "crates"
    / "reasoner"
    / "tests"
    / "fixtures"
    / "trajectory-v1.jsonl"
)
SECRETS = ("AKIAIOSFODNN7EXAMPLE", "ops@example.com", "192.0.2.44")


class ReasonerTrajectoryTests(unittest.TestCase):
    def test_the_line_written_by_the_rust_exporter_is_accepted_by_the_reader(self) -> None:
        items = list(scan_file(FIXTURE))
        self.assertEqual(len(items), 1)
        self.assertNotIsInstance(items[0], Rejected)
        self.assertEqual(len(read_records(FIXTURE)), 1)

    def test_the_record_keeps_the_session_in_order_with_its_tool_calls_answered(self) -> None:
        record = read_records(FIXTURE)[0]
        self.assertEqual(record.identity.role, "reasoner")
        events = record.events
        system, user = events[0], events[1]
        assert isinstance(system, Message)
        assert isinstance(user, Message)
        self.assertEqual(system.role, "system")
        self.assertEqual(user.role, "user")
        calls = [event for event in events if isinstance(event, ToolCall)]
        answered = {event.call_id for event in events if isinstance(event, Observation)}
        failed = [event for event in events if isinstance(event, ErrorEvent)]
        self.assertGreaterEqual(len(calls), 2)
        self.assertEqual(calls[-1].name, "finish")
        self.assertTrue(answered)
        self.assertTrue(answered <= {call.id for call in calls})
        self.assertEqual(failed, [])

    def test_the_outcome_is_a_verified_accept_and_the_producer_terms_are_not_guessed(self) -> None:
        record = read_records(FIXTURE)[0]
        self.assertEqual(record.outcomes.verifier_verdict, "accept")
        self.assertTrue(record.outcomes.verified)
        self.assertEqual(record.outcomes.human_acceptance, "none")
        self.assertEqual(record.provenance.producer.terms, "unknown")
        incident = record.provenance.incident
        assert incident is not None
        self.assertEqual(incident.source, "synthetic")
        self.assertIsNone(record.provenance.repository)
        kinds = [report.kind for report in record.outputs.reports]
        self.assertEqual(kinds, ["verification", "diagnosis"])

    def test_nothing_secret_is_left_and_the_replacements_are_counted(self) -> None:
        text = FIXTURE.read_text(encoding="utf-8")
        for secret in SECRETS:
            self.assertNotIn(secret, text)
        record = read_records(FIXTURE)[0]
        self.assertTrue(record.redaction.applied)
        self.assertGreater(sum(record.redaction.replacements.values()), 0)

    def test_the_privacy_gate_passes_and_unknown_terms_keep_it_out_of_training(self) -> None:
        record = read_records(FIXTURE)[0]
        policy = GatePolicy()
        self.assertEqual(check_record(record, "analysis", policy), ())
        found = [item.gate for item in check_record(record, "sft", policy)]
        self.assertEqual(found, ["terms"])
        result = apply_gates([record], "sft", policy)
        self.assertEqual(len(result.accepted), 0)
        self.assertEqual(len(result.rejected), 1)

    def test_the_cost_and_identity_fields_are_filled_from_the_session(self) -> None:
        record = read_records(FIXTURE)[0]
        self.assertGreater(record.cost.input_tokens, 0)
        self.assertGreater(record.cost.output_tokens, 0)
        self.assertGreaterEqual(record.cost.tool_calls, 2)
        self.assertEqual(len(record.identity.tool_catalog_hash), 64)
        self.assertIsNotNone(record.identity.created_at)
        document = json.loads(FIXTURE.read_text(encoding="utf-8"))
        self.assertEqual(document["schema"], 1)


if __name__ == "__main__":
    unittest.main()
