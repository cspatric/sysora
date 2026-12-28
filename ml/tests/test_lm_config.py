import tempfile
import unittest
from pathlib import Path
from typing import Any

from sysora_ml.lm.config import ConfigError, LmConfig, load_config, parse_config
from test_lm_builders import REVISION, config_document, toml_text, write_workspace


def parsed(method: str = "sft", /, **sections: Any) -> LmConfig:
    return parse_config(config_document(method, **sections), Path("/work"), method)


def problems_of(method: str = "sft", /, **sections: Any) -> str:
    try:
        parse_config(config_document(method, **sections), Path("/work"), method)
    except ConfigError as error:
        return str(error)
    return ""


class ValidConfigurations(unittest.TestCase):
    def test_sft_reads_every_section(self) -> None:
        config = parsed()
        self.assertEqual(config.method, "sft")
        self.assertEqual(config.purpose, "sft")
        self.assertEqual(config.base_model.repository, "example-org/example-model")
        self.assertEqual(config.base_model.revision, REVISION)
        self.assertEqual(config.data.template, "chatml")
        self.assertEqual(config.data.overflow, "drop")
        self.assertEqual(config.data.token_counter, "bytes")
        self.assertFalse(config.data.packing)
        self.assertEqual(config.training.epochs, 2)
        self.assertEqual(config.training.gradient_accumulation, 1)
        self.assertEqual(config.training.scheduler, "cosine")
        self.assertEqual(config.training.attention, "sdpa")
        self.assertIsNone(config.lora)
        self.assertIsNone(config.quantization)

    def test_relative_paths_resolve_against_the_configuration_directory(self) -> None:
        config = parsed(data={"validation": "validation.jsonl", "references": ["held.jsonl"]})
        self.assertEqual(config.data.trajectories, Path("/work/train.jsonl"))
        self.assertEqual(config.data.validation, Path("/work/validation.jsonl"))
        self.assertEqual(config.data.references, (Path("/work/held.jsonl"),))
        absolute = parsed(data={"trajectories": "/data/train.jsonl"})
        self.assertEqual(absolute.data.trajectories, Path("/data/train.jsonl"))

    def test_qlora_needs_and_reads_adapters_and_quantization(self) -> None:
        config = parsed("qlora")
        assert config.lora is not None
        assert config.quantization is not None
        assert config.shape is not None
        self.assertEqual(config.lora.rank, 8)
        self.assertEqual(config.lora.target_modules, ("q_proj", "v_proj"))
        self.assertEqual(config.quantization.quant_type, "nf4")
        self.assertTrue(config.quantization.double_quant)
        self.assertEqual(config.quantization.compute_dtype, "bfloat16")
        self.assertEqual(config.shape.kv_heads, 1)

    def test_distillation_in_the_logits_mode_names_a_teacher_model(self) -> None:
        config = parsed("distill")
        assert config.distillation is not None
        assert config.distillation.teacher_model is not None
        self.assertEqual(config.distillation.mode, "logits")
        self.assertEqual(config.distillation.teacher_model.terms, "open-weights-permissive")
        self.assertIsNone(config.distillation.teacher_outputs)

    def test_distillation_in_the_outputs_mode_names_a_file(self) -> None:
        config = parsed(
            "distill",
            distillation={
                "mode": "outputs",
                "teacher_outputs": "teacher.jsonl",
                "teacher_model": None,
            },
        )
        assert config.distillation is not None
        self.assertEqual(config.distillation.teacher_outputs, Path("/work/teacher.jsonl"))

    def test_dpo_reads_the_preference_table_and_uses_the_preference_purpose(self) -> None:
        config = parsed("dpo")
        assert config.preference is not None
        self.assertEqual(config.purpose, "preference")
        self.assertEqual(config.preference.loss, "sigmoid")
        self.assertEqual(config.preference.beta, 0.1)
        self.assertEqual(config.preference.max_pairs_per_task, 1)

    def test_packing_is_allowed_with_flash_attention(self) -> None:
        config = parsed(data={"packing": True}, training={"attention": "flash_attention_2"})
        self.assertTrue(config.data.packing)

    def test_lora_is_optional_for_the_other_methods(self) -> None:
        lora = {"rank": 4, "alpha": 8, "target_modules": ["q_proj"]}
        self.assertIsNotNone(parsed("sft", lora=lora).lora)
        self.assertIsNotNone(parsed("dpo", lora=lora).lora)


class Refusals(unittest.TestCase):
    def test_unknown_keys_are_rejected_at_every_level(self) -> None:
        self.assertIn("surprise is not a known key", problems_of(surprise=1))
        self.assertIn("training.surprise is not a known key", problems_of(training={"surprise": 1}))
        self.assertIn(
            "base_model.surprise is not a known key", problems_of(base_model={"surprise": 1})
        )
        qlora = problems_of("qlora", quantization={"bits": 4, "surprise": True})
        self.assertIn("quantization.surprise is not a known key", qlora)

    def test_required_keys_are_named(self) -> None:
        for key in ("repository", "revision", "license"):
            message = problems_of(base_model={key: None})
            self.assertIn(f"base_model.{key} is required", message)
        self.assertIn("training.epochs is required", problems_of(training={"epochs": None}))

    def test_the_revision_must_be_a_full_commit_id(self) -> None:
        for revision in ("main", "v1.0", REVISION[:7], REVISION.upper(), REVISION + "0", "g" * 40):
            message = problems_of(
                base_model={"repository": "example-org/m", "revision": revision, "license": "MIT"}
            )
            self.assertIn("40-character lowercase commit id", message, revision)

    def test_the_license_must_be_an_identifier(self) -> None:
        for text in ("do whatever", "Proprietary license v2", ""):
            message = problems_of(
                base_model={"repository": "example-org/m", "revision": REVISION, "license": text}
            )
            self.assertNotEqual(message, "", text)
        self.assertEqual(
            problems_of(
                base_model={
                    "repository": "example-org/m",
                    "revision": REVISION,
                    "license": "LicenseRef-vendor-terms",
                }
            ),
            "",
        )

    def test_the_repository_must_look_like_owner_and_name(self) -> None:
        for repository in ("model", "a/b/c", "../x", "owner/", "owner/na me"):
            message = problems_of(
                base_model={"repository": repository, "revision": REVISION, "license": "MIT"}
            )
            self.assertIn("base_model.repository must be", message, repository)

    def test_ranges_are_checked(self) -> None:
        cases: list[tuple[str, dict[str, Any], str]] = [
            ("training", {"epochs": 0}, "training.epochs"),
            ("training", {"batch_size": 0}, "training.batch_size"),
            ("training", {"learning_rate": 0.0}, "training.learning_rate"),
            ("training", {"learning_rate": 2.0}, "training.learning_rate"),
            ("training", {"warmup_ratio": 0.9}, "training.warmup_ratio"),
            ("training", {"weight_decay": -0.1}, "training.weight_decay"),
            ("training", {"max_grad_norm": 0.0}, "training.max_grad_norm"),
            ("training", {"gradient_accumulation": 0}, "training.gradient_accumulation"),
            ("data", {"max_length": 8}, "data.max_length"),
            ("data", {"ngram": 0}, "data.ngram"),
            ("data", {"overlap": 1.5}, "data.overlap"),
        ]
        for section, change, name in cases:
            self.assertIn(name, problems_of(**{section: change}), f"{section} {change}")

    def test_choices_are_checked(self) -> None:
        cases: list[tuple[str, dict[str, Any]]] = [
            ("data", {"template": "llama"}),
            ("data", {"overflow": "wrap"}),
            ("data", {"token_counter": "tiktoken"}),
            ("training", {"scheduler": "poly"}),
            ("training", {"attention": "flash"}),
            ("training", {"loss_normalization": "mean"}),
        ]
        for section, change in cases:
            self.assertIn("must be one of", problems_of(**{section: change}), str(change))

    def test_booleans_must_be_booleans(self) -> None:
        self.assertIn("must be true or false", problems_of(training={"bf16": "yes"}))
        self.assertIn("must be true or false", problems_of(data={"packing": 1}))

    def test_the_schema_and_the_method_are_checked(self) -> None:
        document = config_document()
        document["schema"] = 2
        with self.assertRaisesRegex(ConfigError, "schema is 2"):
            parse_config(document, Path("/work"), "sft")
        document = config_document()
        document["method"] = "rlhf"
        with self.assertRaisesRegex(ConfigError, "method must be one of"):
            parse_config(document, Path("/work"), None)
        with self.assertRaisesRegex(ConfigError, "method is dpo, and the command is sft"):
            parse_config(config_document("dpo"), Path("/work"), "sft")

    def test_the_name_must_be_plain(self) -> None:
        for name in ("has space", "../up", "", "x" * 200):
            self.assertIn("name", problems_of(name=name), name)

    def test_a_method_needs_its_own_tables(self) -> None:
        self.assertIn("needs a [quantization] table", problems_of("qlora", quantization=None))
        self.assertIn("needs a [lora] table", problems_of("qlora", lora=None))
        self.assertIn("needs a [distillation] table", problems_of("distill", distillation=None))
        self.assertIn("needs a [preference] table", problems_of("dpo", preference=None))

    def test_a_method_refuses_the_tables_of_another(self) -> None:
        self.assertIn(
            "does not take a [preference] table",
            problems_of(preference={"loss": "sigmoid", "beta": 0.1, "reference": "frozen-copy"}),
        )
        self.assertIn("does not take a [quantization] table", problems_of(quantization={"bits": 4}))
        self.assertIn(
            "does not take a [distillation] table",
            problems_of(distillation={"mode": "outputs", "temperature": 1.0, "alpha": 0.5}),
        )

    def test_packing_needs_flash_attention_and_a_supporting_method(self) -> None:
        self.assertIn(
            "needs training.attention to be flash_attention_2", problems_of(data={"packing": True})
        )
        flash = {"attention": "flash_attention_2"}
        self.assertIn(
            "not supported by dpo", problems_of("dpo", data={"packing": True}, training=flash)
        )
        outputs = {"mode": "outputs", "teacher_outputs": "t.jsonl", "teacher_model": None}
        self.assertIn(
            "not supported with the outputs distillation mode",
            problems_of("distill", data={"packing": True}, training=flash, distillation=outputs),
        )

    def test_distillation_modes_need_their_inputs(self) -> None:
        self.assertIn(
            "needs teacher_outputs in the outputs mode",
            problems_of("distill", distillation={"mode": "outputs", "teacher_model": None}),
        )
        self.assertIn(
            "needs a teacher_model in the logits mode",
            problems_of("distill", distillation={"teacher_model": None}),
        )
        self.assertIn(
            "belongs to the outputs mode",
            problems_of("distill", distillation={"teacher_outputs": "t.jsonl"}),
        )

    def test_a_teacher_whose_terms_forbid_training_is_refused(self) -> None:
        for terms in ("hosted-forbids-training", "unknown"):
            teacher = {
                "repository": "example-org/example-teacher",
                "revision": REVISION,
                "license": "Apache-2.0",
                "terms": terms,
            }
            message = problems_of("distill", distillation={"teacher_model": teacher})
            self.assertIn("so the teacher cannot be distilled from", message, terms)

    def test_an_unknown_teacher_terms_value_is_refused(self) -> None:
        teacher = {
            "repository": "example-org/example-teacher",
            "revision": REVISION,
            "license": "Apache-2.0",
            "terms": "free-for-all",
        }
        self.assertIn(
            "must be one of", problems_of("distill", distillation={"teacher_model": teacher})
        )

    def test_the_teacher_revision_is_pinned_too(self) -> None:
        teacher = {
            "repository": "example-org/example-teacher",
            "revision": "main",
            "license": "Apache-2.0",
            "terms": "open-weights-permissive",
        }
        self.assertIn(
            "40-character lowercase commit id",
            problems_of("distill", distillation={"teacher_model": teacher}),
        )

    def test_the_adapter_reference_needs_an_adapter(self) -> None:
        message = problems_of("dpo", preference={"reference": "adapter-disabled"})
        self.assertIn("adapter-disabled needs a [lora] table", message)
        lora = {"rank": 4, "alpha": 8, "target_modules": ["q_proj"]}
        self.assertEqual(
            problems_of("dpo", preference={"reference": "adapter-disabled"}, lora=lora), ""
        )

    def test_preference_values_are_checked(self) -> None:
        self.assertIn("preference.beta", problems_of("dpo", preference={"beta": 0.0}))
        self.assertIn("preference.loss", problems_of("dpo", preference={"loss": "hinge"}))
        self.assertIn(
            "preference.reference", problems_of("dpo", preference={"reference": "precomputed"})
        )

    def test_distillation_values_are_checked(self) -> None:
        self.assertIn(
            "distillation.temperature", problems_of("distill", distillation={"temperature": 0.0})
        )
        self.assertIn("distillation.alpha", problems_of("distill", distillation={"alpha": 1.5}))

    def test_lora_and_quantization_values_are_checked(self) -> None:
        good = {"rank": 8, "alpha": 16, "target_modules": ["q_proj"]}
        self.assertIn("lora.rank", problems_of("qlora", lora={**good, "rank": 0}))
        self.assertIn("lora.dropout", problems_of("qlora", lora={**good, "dropout": 1.0}))
        self.assertIn(
            "lora.target_modules", problems_of("qlora", lora={**good, "target_modules": []})
        )
        self.assertIn(
            "lora.target_modules", problems_of("qlora", lora={**good, "target_modules": ["a b"]})
        )
        self.assertIn(
            "must not repeat", problems_of("qlora", lora={**good, "target_modules": ["q", "q"]})
        )
        self.assertIn("quantization.bits", problems_of("qlora", quantization={"bits": 8}))
        self.assertIn("quantization.type", problems_of("qlora", quantization={"type": "int8"}))

    def test_the_model_shape_must_be_consistent(self) -> None:
        shape = {"layers": 2, "hidden_size": 8, "intermediate_size": 16, "vocab_size": 32}
        self.assertIn(
            "kv_heads must divide attention_heads",
            problems_of("qlora", model_shape={**shape, "attention_heads": 4, "kv_heads": 3}),
        )
        self.assertIn(
            "hidden_size must be a multiple of attention_heads",
            problems_of("qlora", model_shape={**shape, "attention_heads": 3}),
        )

    def test_every_problem_is_reported_at_once(self) -> None:
        message = problems_of(
            training={"epochs": 0, "batch_size": 0}, data={"template": "nope"}, surprise=1
        )
        for part in ("training.epochs", "training.batch_size", "data.template", "surprise"):
            self.assertIn(part, message)


class LoadingFiles(unittest.TestCase):
    def setUp(self) -> None:
        self.directory = tempfile.TemporaryDirectory()
        self.root = Path(self.directory.name)
        self.addCleanup(self.directory.cleanup)

    def test_a_dry_run_does_not_need_the_card(self) -> None:
        path = write_workspace(self.root, card=False)
        config = load_config(path, "sft", dry_run=True)
        self.assertEqual(config.data.card, self.root / "card.toml")
        with self.assertRaisesRegex(ConfigError, "data.card names .* which is not a file"):
            load_config(path, "sft", dry_run=False)

    def test_a_real_run_with_the_card_loads(self) -> None:
        path = write_workspace(self.root)
        self.assertEqual(load_config(path, "sft", dry_run=False).name, "example-run")

    def test_the_trajectory_file_must_exist(self) -> None:
        path = write_workspace(self.root)
        (self.root / "train.jsonl").unlink()
        with self.assertRaisesRegex(ConfigError, "data.trajectories names"):
            load_config(path, "sft", dry_run=True)

    def test_the_named_extra_files_must_exist(self) -> None:
        path = write_workspace(self.root, data={"validation": "validation.jsonl"})
        with self.assertRaisesRegex(ConfigError, "data.validation names"):
            load_config(path, "sft", dry_run=True)
        path = write_workspace(self.root, data={"references": ["missing.jsonl"]})
        with self.assertRaisesRegex(ConfigError, "data.references names"):
            load_config(path, "sft", dry_run=True)
        path = write_workspace(
            self.root,
            "distill",
            distillation={
                "mode": "outputs",
                "teacher_outputs": "missing.jsonl",
                "teacher_model": None,
            },
        )
        with self.assertRaisesRegex(ConfigError, "distillation.teacher_outputs names"):
            load_config(path, "distill", dry_run=True)

    def test_unreadable_files_are_typed_errors(self) -> None:
        with self.assertRaisesRegex(ConfigError, "cannot be read"):
            load_config(self.root / "missing.toml", "sft")
        broken = self.root / "broken.toml"
        broken.write_text("this is = = not toml", encoding="utf-8")
        with self.assertRaisesRegex(ConfigError, "cannot be read"):
            load_config(broken, "sft")
        binary = self.root / "binary.toml"
        binary.write_bytes(b"\xff\xfe\x00")
        with self.assertRaisesRegex(ConfigError, "cannot be read"):
            load_config(binary, "sft")

    def test_a_huge_file_is_refused_before_parsing(self) -> None:
        huge = self.root / "huge.toml"
        huge.write_text("# " + "x" * 300_000, encoding="utf-8")
        with self.assertRaisesRegex(ConfigError, "larger than"):
            load_config(huge, "sft")

    def test_the_command_must_match_the_method(self) -> None:
        path = write_workspace(self.root, "dpo")
        with self.assertRaisesRegex(ConfigError, "method is dpo, and the command is qlora"):
            load_config(path, "qlora", dry_run=True)

    def test_the_text_builder_round_trips(self) -> None:
        text = toml_text(config_document("qlora"))
        path = self.root / "built.toml"
        path.write_text(text, encoding="utf-8")
        write_workspace(self.root, "qlora")
        self.assertEqual(load_config(path, "qlora", dry_run=True).method, "qlora")


if __name__ == "__main__":
    unittest.main()
