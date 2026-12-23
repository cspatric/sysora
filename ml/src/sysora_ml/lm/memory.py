from dataclasses import dataclass

from .config import LoraConfig, ModelShape, QuantizationConfig, TrainingConfig

ESTIMATE_NOTICE = (
    "An estimate computed from the model shape and the configuration, not a measurement. "
    "It leaves out the CUDA context, allocator fragmentation, kernel workspaces and the "
    "tokenizer. Measure the peak memory on the target machine before relying on it."
)
MODULE_NAMES = ("q_proj", "k_proj", "v_proj", "o_proj", "gate_proj", "up_proj", "down_proj")
HALF_PRECISION_BYTES = 2
FULL_PRECISION_BYTES = 4
OPTIMIZER_BYTES_PER_PARAMETER = 8
BLOCK_STATE_BITS = 0.5
DOUBLE_QUANTIZED_STATE_BITS = 0.127
ACTIVATION_BYTES_PER_UNIT = 34
SCORE_BYTES_PER_UNIT = 5
GIBIBYTE = 2**30


class MemoryEstimateError(ValueError):
    pass


@dataclass(frozen=True)
class ParameterCounts:
    linear: int
    embedding: int
    other: int


@dataclass(frozen=True)
class MemoryEstimate:
    quantized_weights: int
    unquantized_weights: int
    adapter_weights: int
    adapter_gradients: int
    optimizer_states: int
    activations: int
    logits: int
    adapter_parameters: int
    parameters: ParameterCounts

    @property
    def total_bytes(self) -> int:
        return (
            self.quantized_weights
            + self.unquantized_weights
            + self.adapter_weights
            + self.adapter_gradients
            + self.optimizer_states
            + self.activations
            + self.logits
        )

    def components(self) -> tuple[tuple[str, int], ...]:
        return (
            ("base weights at 4 bit", self.quantized_weights),
            ("embeddings and norms at 16 bit", self.unquantized_weights),
            ("adapter weights", self.adapter_weights),
            ("adapter gradients", self.adapter_gradients),
            ("optimizer states", self.optimizer_states),
            ("activations", self.activations),
            ("logits and their gradient", self.logits),
        )


def module_shapes(shape: ModelShape) -> dict[str, tuple[int, int]]:
    key_value_width = shape.kv_heads * (shape.hidden_size // shape.attention_heads)
    return {
        "q_proj": (shape.hidden_size, shape.hidden_size),
        "k_proj": (shape.hidden_size, key_value_width),
        "v_proj": (shape.hidden_size, key_value_width),
        "o_proj": (shape.hidden_size, shape.hidden_size),
        "gate_proj": (shape.hidden_size, shape.intermediate_size),
        "up_proj": (shape.hidden_size, shape.intermediate_size),
        "down_proj": (shape.intermediate_size, shape.hidden_size),
    }


def parameter_counts(shape: ModelShape) -> ParameterCounts:
    per_layer = sum(inputs * outputs for inputs, outputs in module_shapes(shape).values())
    tables = 1 if shape.tie_embeddings else 2
    return ParameterCounts(
        linear=shape.layers * per_layer,
        embedding=tables * shape.vocab_size * shape.hidden_size,
        other=(2 * shape.layers + 1) * shape.hidden_size,
    )


def adapter_parameters(shape: ModelShape, lora: LoraConfig) -> int:
    shapes = module_shapes(shape)
    total = 0
    for name in lora.target_modules:
        if name not in shapes:
            raise MemoryEstimateError(
                f"the target module {name} has no known shape, the estimate knows "
                f"{', '.join(MODULE_NAMES)}"
            )
        inputs, outputs = shapes[name]
        total += lora.rank * (inputs + outputs)
    return shape.layers * total


def _activations(shape: ModelShape, training: TrainingConfig, max_length: int) -> int:
    tokens = training.batch_size * max_length
    layer = ACTIVATION_BYTES_PER_UNIT * tokens * shape.hidden_size
    if training.attention == "eager":
        layer += SCORE_BYTES_PER_UNIT * shape.attention_heads * max_length * tokens
    if not training.gradient_checkpointing:
        return shape.layers * layer
    stored = shape.layers * tokens * shape.hidden_size * HALF_PRECISION_BYTES
    return stored + layer


def estimate_qlora_memory(
    shape: ModelShape,
    lora: LoraConfig,
    quantization: QuantizationConfig,
    training: TrainingConfig,
    max_length: int,
) -> MemoryEstimate:
    counts = parameter_counts(shape)
    state_bits = DOUBLE_QUANTIZED_STATE_BITS if quantization.double_quant else BLOCK_STATE_BITS
    trainable = adapter_parameters(shape, lora)
    return MemoryEstimate(
        quantized_weights=round(counts.linear * (quantization.bits + state_bits) / 8),
        unquantized_weights=(counts.embedding + counts.other) * HALF_PRECISION_BYTES,
        adapter_weights=trainable * FULL_PRECISION_BYTES,
        adapter_gradients=trainable * FULL_PRECISION_BYTES,
        optimizer_states=trainable * OPTIMIZER_BYTES_PER_PARAMETER,
        activations=_activations(shape, training, max_length),
        logits=2 * training.batch_size * max_length * shape.vocab_size * FULL_PRECISION_BYTES,
        adapter_parameters=trainable,
        parameters=counts,
    )
