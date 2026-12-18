import dataclasses
import json
import tempfile
import unittest
from pathlib import Path
from typing import Any

from sysora_ml.lm import plan as planning
from sysora_ml.lm.config import LmConfig, load_config
from sysora_ml.lm.examples import DataError
from sysora_ml.lm.template import count_bytes, segments, template_for
from sysora_ml.trajectories.reader import read_records
from test_lm_builders import CARD_FIXTURE, write_workspace


class Planning(unittest.TestCase):
    def setUp(self) -> None:
        self.directory = tempfile.TemporaryDirectory()
        self.root = Path(self.directory.name)
        self.addCleanup(self.directory.cleanup)

    def config(self, method: str = "sft", *, dry_run: bool = True, **sections: Any) -> LmConfig:
        return load_config(write_workspace(self.root, method, **sections), method, dry_run=dry_run)

    def test_sft_counts_records_examples_tokens_and_steps(self) -> None:
        config = self.config()
        found = planning.build_plan(config)
        self.assertEqual((found.records, found.examples, found.pairs), (6, 6, 0))
        self.assertEqual(found.skipped, {})
        expected = sum(
            count_bytes(segment.text)
            for record in read_records(config.data.trajectories)
            for segment in segments(record, template_for("chatml"))
        )
        self.assertEqual(found.tokens, expected)
        self.assertGreater(found.trained_tokens, 0)
        self.assertLess(found.trained_tokens, found.tokens)
        self.assertLessEqual(found.longest, found.tokens)
        self.assertEqual(
            (found.rows_per_epoch, found.steps_per_epoch, found.total_steps), (6, 3, 6)
        )

    def test_accumulation_and_epochs_change_the_steps(self) -> None:
        found = planning.build_plan(
            self.config(training={"gradient_accumulation": 2, "epochs": 3, "batch_size": 2})
        )
        self.assertEqual((found.steps_per_epoch, found.total_steps), (2, 6))

    def test_packing_counts_packed_rows(self) -> None:
        found = planning.build_plan(
            self.config(
                data={"packing": True}, training={"attention": "flash_attention_2", "batch_size": 1}
            )
        )
        self.assertEqual(found.rows_per_epoch, 1)
        self.assertEqual(found.steps_per_epoch, 1)
        self.assertTrue(found.packing)

    def test_a_small_limit_skips_examples_and_the_plan_says_so(self) -> None:
        found = planning.build_plan(self.config(data={"max_length": 400, "overflow": "drop"}))
        self.assertEqual(found.examples, 0)
        self.assertEqual(found.skipped, {"too_long": 6})
        self.assertEqual(found.total_steps, 0)

    def test_the_counting_function_changes_the_token_count(self) -> None:
        by_bytes = planning.build_plan(self.config())
        by_quarter = planning.build_plan(self.config(data={"token_counter": "chars4"}))
        self.assertLess(by_quarter.tokens, by_bytes.tokens)
        self.assertEqual(by_quarter.token_counter, "chars4")

    def test_dpo_plans_pairs(self) -> None:
        found = planning.build_plan(self.config("dpo"))
        self.assertEqual((found.records, found.examples, found.pairs), (8, 0, 4))
        self.assertEqual((found.rows_per_epoch, found.steps_per_epoch), (4, 2))

    def test_qlora_estimates_memory_when_the_shape_is_given(self) -> None:
        found = planning.build_plan(self.config("qlora"))
        assert found.memory is not None
        self.assertGreater(found.memory.total_bytes, 0)
        self.assertIn("not a measurement", found.memory_note)

    def test_qlora_without_a_shape_says_so_instead_of_guessing(self) -> None:
        found = planning.build_plan(self.config("qlora", model_shape=None))
        self.assertIsNone(found.memory)
        self.assertIn("model_shape", found.memory_note)
        self.assertIn("unavailable", planning.render_plan(found, dry_run=True))

    def test_the_other_methods_give_no_memory_estimate(self) -> None:
        found = planning.build_plan(self.config())
        self.assertIsNone(found.memory)
        self.assertEqual(found.memory_note, "only provided for qlora")

    def test_the_gates_and_terms_are_listed(self) -> None:
        found = planning.build_plan(self.config())
        self.assertEqual(found.gates, ("privacy", "terms", "license", "poisoning"))
        self.assertEqual(found.allowed_terms, ("open-weights-permissive", "operator-own"))
        restricted = planning.build_plan(self.config(data={"allow_restricted_terms": True}))
        self.assertIn("open-weights-restricted", restricted.allowed_terms)

    def test_references_add_the_contamination_gate(self) -> None:
        (self.root / "held.jsonl").write_text(
            json.dumps({"id": "held-1", "text": "an unrelated sentence about something else"})
            + "\n",
            encoding="utf-8",
        )
        found = planning.build_plan(self.config(data={"references": ["held.jsonl"]}))
        self.assertEqual(found.gates[-1], "contamination")

    def test_the_card_is_validated_when_present(self) -> None:
        config = self.config()
        self.assertTrue(planning.build_plan(config).card_found)
        (self.root / "card.toml").unlink()
        absent = planning.build_plan(config)
        self.assertFalse(absent.card_found)
        self.assertIn("not found, a real run needs it", planning.render_plan(absent, dry_run=True))

    def test_an_invalid_card_stops_the_plan(self) -> None:
        config = self.config()
        text = CARD_FIXTURE.read_text(encoding="utf-8")
        start = text.index("known_gaps")
        end = text.index("purpose")
        (self.root / "card.toml").write_text(text[:start] + text[end:], encoding="utf-8")
        with self.assertRaisesRegex(DataError, "has .* problems, the first is"):
            planning.build_plan(config)

    def test_a_card_for_another_purpose_is_refused(self) -> None:
        config = self.config("dpo")
        (self.root / "card.toml").write_text(
            CARD_FIXTURE.read_text(encoding="utf-8"), encoding="utf-8"
        )
        with self.assertRaisesRegex(DataError, "is for sft, and the method dpo needs preference"):
            planning.build_plan(config)

    def test_a_trace_card_is_refused(self) -> None:
        config = self.config()
        traces = CARD_FIXTURE.with_name("traces.toml")
        (self.root / "card.toml").write_text(traces.read_text(encoding="utf-8"), encoding="utf-8")
        with self.assertRaisesRegex(DataError, "must have the kind trajectories"):
            planning.build_plan(config)

    def test_the_backend_lists_the_packages_each_method_needs(self) -> None:
        plain = planning.build_plan(self.config())
        quantized = planning.build_plan(self.config("qlora"))
        self.assertEqual(list(plain.backend), ["torch", "transformers", "accelerate"])
        self.assertEqual(
            list(quantized.backend),
            ["torch", "transformers", "accelerate", "peft", "bitsandbytes"],
        )


class Rendering(unittest.TestCase):
    def setUp(self) -> None:
        self.directory = tempfile.TemporaryDirectory()
        self.root = Path(self.directory.name)
        self.addCleanup(self.directory.cleanup)
        config = load_config(write_workspace(self.root, "qlora"), "qlora", dry_run=True)
        self.plan = planning.build_plan(config)

    def test_the_text_says_that_nothing_ran(self) -> None:
        text = planning.render_plan(self.plan, dry_run=True)
        self.assertIn(
            "dry run: no model was loaded, nothing was downloaded and no training ran", text
        )
        self.assertIn("base model: example-org/example-model at 0123456789abcdef", text)
        self.assertIn("(a counting function, not the tokenizer, so only an estimate)", text)
        self.assertIn("memory estimate:", text)
        self.assertIn("Measure the peak memory", text)
        self.assertIn("backend packages: torch", text)
        self.assertIn("6 steps in total", text)

    def test_the_text_of_a_real_run_plan_does_not_claim_a_dry_run(self) -> None:
        text = planning.render_plan(self.plan, dry_run=False)
        self.assertNotIn("dry run", text)
        self.assertIn("plan for a training run", text)

    def test_the_document_is_json_and_marks_the_tokens_as_estimated(self) -> None:
        document = planning.plan_document(self.plan)
        text = json.dumps(document)
        self.assertEqual(json.loads(text)["tokens"]["estimated"], True)
        self.assertEqual(json.loads(text)["steps"]["total"], 6)
        self.assertIsNotNone(json.loads(text)["memory_estimate"])

    def test_a_teacher_is_shown(self) -> None:
        config = load_config(write_workspace(self.root, "distill"), "distill", dry_run=True)
        found = planning.build_plan(config)
        text = planning.render_plan(found, dry_run=True)
        self.assertIn("teacher model: example-org/example-teacher at fedcba98", text)
        self.assertIn("terms open-weights-permissive", text)
        document = planning.plan_document(found)
        assert found.teacher is not None
        self.assertEqual(document["teacher_model"], dataclasses.asdict(found.teacher))


if __name__ == "__main__":
    unittest.main()
