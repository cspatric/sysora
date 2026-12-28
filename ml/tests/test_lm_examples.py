import json
import tempfile
import unittest
from pathlib import Path
from typing import Any

from sysora_ml.lm import examples
from sysora_ml.lm.config import LmConfig, load_config
from sysora_ml.lm.template import ByteTokenizer, CountingTokenizer, counter_for, template_for
from sysora_ml.trajectories.reader import read_records
from test_lm_builders import (
    config_document,
    preference_documents,
    write_lines,
    write_workspace,
)
from test_trajectories_builders import dataset_documents, document

CHATML = template_for("chatml")
BYTES = ByteTokenizer()


class Workspace(unittest.TestCase):
    def setUp(self) -> None:
        self.directory = tempfile.TemporaryDirectory()
        self.root = Path(self.directory.name)
        self.addCleanup(self.directory.cleanup)

    def config(self, method: str = "sft", **sections: Any) -> LmConfig:
        path = write_workspace(self.root, method, **sections)
        return load_config(path, method, dry_run=False)


class LoadingWithGates(Workspace):
    def load(self, documents: list[dict[str, Any]], **data: Any) -> None:
        config = self.config(data=data) if data else self.config()
        write_lines(self.root / "train.jsonl", documents)
        examples.load_gated(config.data.trajectories, "sft", config.data)

    def test_a_clean_dataset_loads(self) -> None:
        config = self.config()
        loaded = examples.load_gated(config.data.trajectories, "sft", config.data)
        self.assertEqual([record.id for record in loaded], [f"traj-{n}" for n in range(1, 7)])

    def test_an_unverified_outcome_is_refused_for_training(self) -> None:
        documents = dataset_documents()
        documents[2]["outcomes"]["verified"] = False
        documents[2]["outcomes"]["verifier_verdict"] = "none"
        with self.assertRaisesRegex(examples.DataError, r"1 of 6 .* \(poisoning 1\).*traj-3"):
            self.load(documents)

    def test_the_failure_names_the_remedy(self) -> None:
        documents = dataset_documents()
        documents[0]["provenance"]["producer"]["terms"] = "hosted-forbids-training"
        with self.assertRaisesRegex(examples.DataError, "run sysora-ml trajectories gates"):
            self.load(documents)

    def test_terms_that_forbid_training_are_refused(self) -> None:
        for terms in ("hosted-forbids-training", "unknown"):
            documents = [document(f"traj-{n}", task=f"task {n}", terms=terms) for n in range(2)]
            with self.assertRaisesRegex(examples.DataError, r"terms 2"):
                self.load(documents, allow_restricted_terms=True)

    def test_restricted_terms_need_the_opt_in(self) -> None:
        documents = [document("traj-1", terms="open-weights-restricted")]
        with self.assertRaisesRegex(examples.DataError, r"terms 1"):
            self.load(documents)
        self.load(documents, allow_restricted_terms=True)

    def test_a_record_without_redaction_is_refused(self) -> None:
        with self.assertRaisesRegex(examples.DataError, r"privacy 1"):
            self.load([document("traj-1", redacted=False)])

    def test_a_copyleft_repository_is_refused(self) -> None:
        with self.assertRaisesRegex(examples.DataError, r"license 1"):
            self.load([document("traj-1", repository_license="GPL-3.0-only")])

    def test_a_record_that_matches_a_reference_is_refused(self) -> None:
        (self.root / "held.jsonl").write_text(
            json.dumps(
                {
                    "id": "held-1",
                    "text": "Fix the parser so that it strips the spaces around each field.",
                }
            )
            + "\n",
            encoding="utf-8",
        )
        with self.assertRaisesRegex(examples.DataError, r"contamination 1"):
            self.load(
                [document("traj-1")],
                references=["held.jsonl"],
            )

    def test_an_empty_file_is_refused(self) -> None:
        config = self.config()
        (self.root / "train.jsonl").write_text("", encoding="utf-8")
        with self.assertRaisesRegex(examples.DataError, "holds no trajectory"):
            examples.load_gated(config.data.trajectories, "sft", config.data)

    def test_the_preference_purpose_keeps_verified_rejections(self) -> None:
        config = self.config("dpo")
        loaded = examples.load_gated(config.data.trajectories, "preference", config.data)
        self.assertEqual(len(loaded), 8)
        with self.assertRaisesRegex(examples.DataError, r"poisoning 4"):
            examples.load_gated(config.data.trajectories, "sft", config.data)


class LoadingDatasets(Workspace):
    def test_validation_and_teacher_files_load_too(self) -> None:
        write_lines(
            self.root / "validation.jsonl",
            [
                document(
                    "val-1",
                    repository="repo-v",
                    incident="incident-v",
                    task="validation task",
                    task_id="task-v",
                )
            ],
        )
        write_lines(
            self.root / "teacher.jsonl",
            [
                document(
                    "teach-1",
                    repository="repo-a",
                    incident="incident-1",
                    task="teacher task",
                    task_id="task-t",
                )
            ],
        )
        config = self.config(
            "distill",
            data={"validation": "validation.jsonl"},
            distillation={
                "mode": "outputs",
                "teacher_outputs": "teacher.jsonl",
                "teacher_model": None,
            },
        )
        dataset = examples.load_dataset(config)
        self.assertEqual(len(dataset.train), 6)
        self.assertEqual([record.id for record in dataset.validation], ["val-1"])
        self.assertEqual([record.id for record in dataset.teacher], ["teach-1"])

    def test_a_shared_repository_between_training_and_validation_is_a_leak(self) -> None:
        write_lines(
            self.root / "validation.jsonl",
            [document("val-1", repository="repo-a", incident="incident-v", task="validation task")],
        )
        config = self.config(data={"validation": "validation.jsonl"})
        with self.assertRaisesRegex(examples.DataError, "share 1 groups: repository repo-a"):
            examples.load_dataset(config)

    def test_a_shared_incident_between_training_and_validation_is_a_leak(self) -> None:
        write_lines(
            self.root / "validation.jsonl",
            [document("val-1", repository="repo-v", incident="incident-1", task="validation task")],
        )
        config = self.config(data={"validation": "validation.jsonl"})
        with self.assertRaisesRegex(examples.DataError, "incident incident-1"):
            examples.load_dataset(config)

    def test_a_repeated_trajectory_id_is_refused(self) -> None:
        write_lines(
            self.root / "validation.jsonl",
            [
                document(
                    "traj-1", repository="repo-v", incident="incident-v", task="validation task"
                )
            ],
        )
        config = self.config(data={"validation": "validation.jsonl"})
        with self.assertRaisesRegex(examples.DataError, "traj-1 appears more than once"):
            examples.load_dataset(config)


class Encoding(Workspace):
    def records(self) -> list[Any]:
        return read_records(self.root / "train.jsonl")

    def test_the_mask_trains_exactly_the_assistant_bytes(self) -> None:
        self.config()
        first = self.records()[0]
        built, skipped = examples.build_examples([first], CHATML, BYTES, 100_000, "drop")
        self.assertEqual(len(built), 1)
        self.assertEqual(dict(skipped), {})
        example = built[0]
        trained = bytes(
            token for token, flag in zip(example.input_ids, example.loss_mask, strict=True) if flag
        ).decode("utf-8")
        self.assertEqual(
            trained,
            '{"tool_call":{"arguments":{"path":"src/parser.py"},"id":"call-1","name":"fs.read"}}'
            "<|im_end|>\n"
            "I will strip every field.<|im_end|>\n"
            "The parser now strips each field.<|im_end|>\n",
        )
        self.assertEqual(example.length, len(example.loss_mask))
        self.assertEqual(example.trained, sum(example.loss_mask))
        self.assertEqual(example.task_id, "task-1")

    def test_an_example_that_is_too_long_is_dropped_or_truncated(self) -> None:
        self.config()
        first = self.records()[0]
        full, _ = examples.build_examples([first], CHATML, BYTES, 100_000, "drop")
        limit = full[0].length - 40
        dropped, skipped = examples.build_examples([first], CHATML, BYTES, limit, "drop")
        self.assertEqual(dropped, [])
        self.assertEqual(dict(skipped), {"too_long": 1})
        cut, skipped = examples.build_examples([first], CHATML, BYTES, limit, "truncate")
        self.assertEqual(cut[0].length, limit)
        self.assertEqual(cut[0].input_ids, full[0].input_ids[:limit])
        self.assertEqual(dict(skipped), {})

    def test_an_example_with_no_trained_token_is_skipped(self) -> None:
        self.config()
        first = self.records()[0]
        built, skipped = examples.build_examples([first], CHATML, BYTES, 60, "truncate")
        self.assertEqual(built, [])
        self.assertEqual(dict(skipped), {"no_trained_tokens": 1})

    def test_the_source_and_the_weight_are_kept(self) -> None:
        self.config()
        built, _ = examples.build_examples(
            self.records()[:2], CHATML, BYTES, 100_000, "drop", source="teacher", weight=0.25
        )
        self.assertEqual({item.source for item in built}, {"teacher"})
        self.assertEqual({item.weight for item in built}, {0.25})

    def test_the_counting_tokenizer_gives_the_same_lengths_as_the_byte_tokenizer(self) -> None:
        self.config()
        record = self.records()[0]
        counting = CountingTokenizer(counter_for("bytes"))
        real, _ = examples.build_examples([record], CHATML, BYTES, 100_000, "drop")
        counted, _ = examples.build_examples([record], CHATML, counting, 100_000, "drop")
        self.assertEqual(real[0].length, counted[0].length)
        self.assertEqual(real[0].loss_mask, counted[0].loss_mask)


class Preferences(Workspace):
    def build(self, per_task: int = 1, records: Any = None) -> tuple[list[Any], Any]:
        config = self.config("dpo")
        loaded = records if records is not None else read_records(config.data.trajectories)
        return examples.preference_pairs(loaded, CHATML, BYTES, 100_000, "drop", per_task)

    def test_each_task_gives_one_pair_of_an_accepted_and_a_rejected_run(self) -> None:
        pairs, skipped = self.build()
        self.assertEqual([pair.task_id for pair in pairs], ["task-1", "task-2", "task-3", "task-4"])
        self.assertEqual(dict(skipped), {"unpaired": 0})
        self.assertEqual(pairs[0].chosen.id, "traj-1-good")
        self.assertEqual(pairs[0].rejected.id, "traj-1-bad")
        self.assertNotEqual(pairs[0].chosen.input_ids, pairs[0].rejected.input_ids)

    def test_the_two_sides_share_the_prompt(self) -> None:
        pairs, _ = self.build()
        pair = pairs[0]
        prompt = b"<|im_start|>assistant\n"
        left = bytes(pair.chosen.input_ids)
        right = bytes(pair.rejected.input_ids)
        self.assertEqual(left[: left.index(prompt)], right[: right.index(prompt)])

    def test_unmatched_runs_are_counted(self) -> None:
        extra = document(
            "extra-good",
            task_id="task-1",
            task="Fix the parser: variant 1 of the failing test.",
            repository="repo-a",
            incident="incident-1",
        )
        config = self.config("dpo")
        loaded = [*read_records(config.data.trajectories), *read_records_from([extra], self.root)]
        pairs, skipped = self.build(records=loaded)
        self.assertEqual(len(pairs), 4)
        self.assertEqual(skipped["unpaired"], 1)

    def test_a_pair_with_different_prompts_is_skipped(self) -> None:
        documents = preference_documents()
        documents[1] = document(
            "traj-1-bad",
            task_id="task-1",
            task="A different task text.",
            verdict="reject",
            regression=None,
            patch_applied=False,
            repository="repo-a",
            incident="incident-1",
        )
        self.config("dpo")
        write_lines(self.root / "train.jsonl", documents)
        config = load_config(self.root / "config.toml", "dpo", dry_run=False)
        pairs, skipped = examples.preference_pairs(
            read_records(config.data.trajectories), CHATML, BYTES, 100_000, "drop", 1
        )
        self.assertEqual(len(pairs), 3)
        self.assertEqual(skipped["different_prompt"], 1)

    def test_the_number_of_pairs_per_task_is_limited(self) -> None:
        documents = preference_documents()
        for number in (1, 2):
            documents.append(
                document(
                    f"traj-1-good-{number}",
                    task_id="task-1",
                    task="Fix the parser: variant 1 of the failing test.",
                    repository="repo-a",
                    incident="incident-1",
                )
            )
            documents.append(
                document(
                    f"traj-1-bad-{number}",
                    task_id="task-1",
                    task="Fix the parser: variant 1 of the failing test.",
                    verdict="reject",
                    regression=None,
                    patch_applied=False,
                    repository="repo-a",
                    incident="incident-1",
                )
            )
        self.config("dpo")
        write_lines(self.root / "train.jsonl", documents)
        config = load_config(self.root / "config.toml", "dpo", dry_run=False)
        loaded = read_records(config.data.trajectories)
        one, _ = examples.preference_pairs(loaded, CHATML, BYTES, 100_000, "drop", 1)
        three, _ = examples.preference_pairs(loaded, CHATML, BYTES, 100_000, "drop", 3)
        self.assertEqual(len([pair for pair in one if pair.task_id == "task-1"]), 1)
        self.assertEqual(len([pair for pair in three if pair.task_id == "task-1"]), 3)

    def test_a_pair_that_is_too_long_is_dropped_and_counted(self) -> None:
        config = self.config("dpo")
        loaded = read_records(config.data.trajectories)
        pairs, skipped = examples.preference_pairs(loaded, CHATML, BYTES, 200, "drop", 1)
        self.assertEqual(pairs, [])
        self.assertEqual(skipped["too_long"], 8)


def read_records_from(documents: list[dict[str, Any]], root: Path) -> list[Any]:
    path = write_lines(root / "extra.jsonl", documents)
    return read_records(path)


class BuildingTrainingData(Workspace):
    def test_sft_builds_examples_and_no_pairs(self) -> None:
        config = self.config()
        dataset = examples.load_dataset(config)
        data = examples.build_training_data(config, dataset, BYTES)
        self.assertEqual(len(data.train), 6)
        self.assertEqual(data.train_pairs, ())
        self.assertEqual({item.weight for item in data.train}, {1.0})

    def test_dpo_builds_pairs_and_no_examples(self) -> None:
        config = self.config("dpo")
        data = examples.build_training_data(config, examples.load_dataset(config), BYTES)
        self.assertEqual(len(data.train_pairs), 4)
        self.assertEqual(data.train, ())

    def test_the_outputs_mode_weights_hard_and_teacher_examples(self) -> None:
        write_lines(
            self.root / "teacher.jsonl",
            [
                document(
                    "teach-1",
                    repository="repo-a",
                    incident="incident-1",
                    task="teacher task",
                    task_id="task-t",
                )
            ],
        )
        config = self.config(
            "distill",
            distillation={
                "mode": "outputs",
                "alpha": 0.25,
                "teacher_outputs": "teacher.jsonl",
                "teacher_model": None,
            },
        )
        data = examples.build_training_data(config, examples.load_dataset(config), BYTES)
        by_source = {item.source: item.weight for item in data.train}
        self.assertEqual(by_source, {"hard": 0.75, "teacher": 0.25})
        self.assertEqual(len(data.train), 7)

    def test_the_logits_mode_keeps_unit_weights(self) -> None:
        config = self.config("distill")
        data = examples.build_training_data(config, examples.load_dataset(config), BYTES)
        self.assertEqual({item.weight for item in data.train}, {1.0})

    def test_skipped_examples_are_totalled_over_all_files(self) -> None:
        config = self.config(data={"max_length": 64})
        data = examples.build_training_data(config, examples.load_dataset(config), BYTES)
        self.assertEqual(data.train, ())
        self.assertEqual(dict(data.skipped), {"too_long": 6})

    def test_the_config_helper_documents_every_key(self) -> None:
        self.assertEqual(config_document()["data"]["template"], "chatml")


if __name__ == "__main__":
    unittest.main()
