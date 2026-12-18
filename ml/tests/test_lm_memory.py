import dataclasses
import unittest
from pathlib import Path

from sysora_ml.lm import memory
from sysora_ml.lm.config import LmConfig, ModelShape, parse_config
from test_lm_builders import SHAPE, config_document


def configuration(**sections: object) -> LmConfig:
    return parse_config(config_document("qlora", **sections), Path("/work"), "qlora")


def estimate(config: LmConfig, max_length: int = 16) -> memory.MemoryEstimate:
    assert config.shape and config.lora and config.quantization
    return memory.estimate_qlora_memory(
        config.shape, config.lora, config.quantization, config.training, max_length
    )


class Parameters(unittest.TestCase):
    def test_the_counts_match_a_hand_computation(self) -> None:
        shape = configuration().shape
        assert shape is not None
        counts = memory.parameter_counts(shape)
        self.assertEqual(counts.linear, 2 * (64 + 32 + 32 + 64 + 128 + 128 + 128))
        self.assertEqual(counts.linear, 1152)
        self.assertEqual(counts.embedding, 2 * 32 * 8)
        self.assertEqual(counts.other, 5 * 8)

    def test_tied_embeddings_count_once(self) -> None:
        shape = configuration().shape
        assert shape is not None
        tied = dataclasses.replace(shape, tie_embeddings=True)
        self.assertEqual(memory.parameter_counts(tied).embedding, 32 * 8)

    def test_the_module_shapes_use_the_key_value_width(self) -> None:
        shape = configuration().shape
        assert shape is not None
        shapes = memory.module_shapes(shape)
        self.assertEqual(shapes["q_proj"], (8, 8))
        self.assertEqual(shapes["k_proj"], (8, 4))
        self.assertEqual(shapes["down_proj"], (16, 8))

    def test_the_adapter_parameters_follow_rank_and_targets(self) -> None:
        config = configuration(lora={"rank": 4})
        assert config.shape and config.lora
        self.assertEqual(
            memory.adapter_parameters(config.shape, config.lora), 2 * (4 * 16 + 4 * 12)
        )

    def test_an_unknown_target_module_is_refused(self) -> None:
        config = configuration(lora={"target_modules": ["q_proj", "c_attn"]})
        assert config.shape and config.lora
        with self.assertRaisesRegex(memory.MemoryEstimateError, "c_attn has no known shape"):
            memory.adapter_parameters(config.shape, config.lora)


class Estimate(unittest.TestCase):
    def test_the_components_match_a_hand_computation(self) -> None:
        config = configuration(lora={"rank": 4}, training={"batch_size": 1})
        found = estimate(config)
        self.assertEqual(found.adapter_parameters, 224)
        self.assertEqual(found.quantized_weights, round(1152 * (4 + 0.127) / 8))
        self.assertEqual(found.quantized_weights, 594)
        self.assertEqual(found.unquantized_weights, (512 + 40) * 2)
        self.assertEqual(found.adapter_weights, 224 * 4)
        self.assertEqual(found.adapter_gradients, 224 * 4)
        self.assertEqual(found.optimizer_states, 224 * 8)
        self.assertEqual(found.activations, 2 * 16 * 8 * 2 + 34 * 16 * 8)
        self.assertEqual(found.activations, 512 + 4352)
        self.assertEqual(found.logits, 2 * 16 * 32 * 4)
        self.assertEqual(found.logits, 4096)

    def test_the_total_is_the_sum_of_the_components(self) -> None:
        found = estimate(configuration())
        self.assertEqual(found.total_bytes, sum(size for _, size in found.components()))

    def test_without_double_quantization_the_state_costs_more(self) -> None:
        double = estimate(configuration(quantization={"double_quant": True}))
        plain = estimate(configuration(quantization={"double_quant": False}))
        self.assertEqual(plain.quantized_weights, round(1152 * (4 + 0.5) / 8))
        self.assertGreater(plain.quantized_weights, double.quantized_weights)

    def test_without_checkpointing_every_layer_keeps_its_activations(self) -> None:
        with_checkpointing = estimate(configuration(training={"batch_size": 1}))
        without = estimate(
            configuration(training={"batch_size": 1, "gradient_checkpointing": False})
        )
        self.assertEqual(without.activations, 2 * 34 * 16 * 8)
        self.assertGreater(without.activations, with_checkpointing.activations)

    def test_eager_attention_adds_the_score_matrices(self) -> None:
        fused = estimate(configuration(training={"batch_size": 1}))
        eager = estimate(configuration(training={"batch_size": 1, "attention": "eager"}))
        self.assertEqual(eager.activations - fused.activations, 5 * 2 * 16 * 16)

    def test_a_longer_sequence_and_a_larger_batch_cost_more(self) -> None:
        base = estimate(configuration(training={"batch_size": 1}))
        longer = estimate(configuration(training={"batch_size": 1}), max_length=32)
        larger = estimate(configuration(training={"batch_size": 2}))
        self.assertGreater(longer.activations, base.activations)
        self.assertEqual(longer.logits, 2 * base.logits)
        self.assertEqual(larger.logits, 2 * base.logits)

    def test_a_higher_rank_costs_more_adapter_memory(self) -> None:
        small = estimate(configuration(lora={"rank": 4}))
        large = estimate(configuration(lora={"rank": 16}))
        self.assertEqual(large.adapter_parameters, 4 * small.adapter_parameters)
        self.assertEqual(large.optimizer_states, 4 * small.optimizer_states)

    def test_the_notice_says_it_is_an_estimate_to_measure(self) -> None:
        self.assertIn("not a measurement", memory.ESTIMATE_NOTICE)
        self.assertIn("Measure", memory.ESTIMATE_NOTICE)

    def test_the_shape_dataclass_is_the_one_the_config_reads(self) -> None:
        shape = configuration().shape
        self.assertEqual(shape, ModelShape(SHAPE["layers"], 8, 16, 32, 2, 1, False))


if __name__ == "__main__":
    unittest.main()
