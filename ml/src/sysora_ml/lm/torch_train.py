import importlib
import time
from collections.abc import Callable
from pathlib import Path
from types import ModuleType
from typing import Any

from . import torch_losses as tl
from .batching import Batch, PairBatch, batches, pair_batches
from .config import LmConfig
from .examples import TrainingData, build_training_data, load_dataset
from .report import RunOutcome

Tensor = Any


class TrainingError(ValueError):
    pass


class HubTokenizer:
    def __init__(self, tokenizer: Tensor) -> None:
        self._tokenizer = tokenizer
        pad = tokenizer.pad_token_id
        self.pad_id = int(tokenizer.eos_token_id if pad is None else pad)

    def encode(self, text: str) -> list[int]:
        return list(self._tokenizer.encode(text, add_special_tokens=False))


def _load_model(config: LmConfig, repository: str, revision: str, torch: ModuleType) -> Tensor:
    transformers = importlib.import_module("transformers")
    arguments: dict[str, Any] = {
        "revision": revision,
        "attn_implementation": config.training.attention,
        "torch_dtype": torch.bfloat16 if config.training.bf16 else torch.float32,
    }
    if config.quantization is not None:
        arguments["quantization_config"] = transformers.BitsAndBytesConfig(
            load_in_4bit=True,
            bnb_4bit_quant_type=config.quantization.quant_type,
            bnb_4bit_use_double_quant=config.quantization.double_quant,
            bnb_4bit_compute_dtype=getattr(torch, config.quantization.compute_dtype),
        )
        arguments["device_map"] = {"": 0}
    return transformers.AutoModelForCausalLM.from_pretrained(repository, **arguments)


def _frozen(model: Tensor) -> Tensor:
    model.eval()
    model.requires_grad_(False)
    return model


def _adapters(config: LmConfig, model: Tensor) -> Tensor:
    if config.lora is None:
        return model
    peft = importlib.import_module("peft")
    if config.quantization is not None:
        model = peft.prepare_model_for_kbit_training(
            model, use_gradient_checkpointing=config.training.gradient_checkpointing
        )
    settings = peft.LoraConfig(
        r=config.lora.rank,
        lora_alpha=config.lora.alpha,
        lora_dropout=config.lora.dropout,
        target_modules=list(config.lora.target_modules),
        task_type="CAUSAL_LM",
    )
    return peft.get_peft_model(model, settings)


def _tensors(torch: ModuleType, batch: Batch, device: str, packed: bool) -> dict[str, Tensor]:
    found = {
        "input_ids": torch.tensor(batch.input_ids, device=device),
        "attention_mask": torch.tensor(batch.attention_mask, device=device),
    }
    if packed:
        found["position_ids"] = torch.tensor(batch.position_ids, device=device)
    return found


def _logits(model: Tensor, inputs: dict[str, Tensor]) -> Tensor:
    return model(**inputs).logits


def _supervised(
    config: LmConfig, model: Tensor, teacher: Tensor, batch: Batch, torch: ModuleType, device: str
) -> Tensor:
    inputs = _tensors(torch, batch, device, config.data.packing)
    mask = torch.tensor(batch.loss_mask, device=device)
    logits, labels, shifted = tl.shift_for_causal(_logits(model, inputs), inputs["input_ids"], mask)
    distillation = config.distillation
    if teacher is not None and distillation is not None:
        with torch.no_grad():
            reference = _logits(teacher, inputs)[:, :-1]
        if reference.shape != logits.shape:
            raise TrainingError("the teacher and the student must share one vocabulary")
        return tl.distillation_loss(
            logits,
            reference,
            labels,
            shifted,
            temperature=distillation.temperature,
            alpha=distillation.alpha,
            normalization=config.training.loss_normalization,
        )[0]
    weights = torch.tensor(batch.weights, device=device, dtype=torch.float32)
    if bool((weights != 1.0).any()):
        return tl.weighted_example_loss(tl.sequence_cross_entropy(logits, labels, shifted), weights)
    return tl.masked_cross_entropy(logits, labels, shifted, config.training.loss_normalization)


def _sequence(model: Tensor, torch: ModuleType, side: Batch, device: str) -> Tensor:
    inputs = _tensors(torch, side, device, False)
    mask = torch.tensor(side.loss_mask, device=device)
    logits, labels, shifted = tl.shift_for_causal(_logits(model, inputs), inputs["input_ids"], mask)
    return tl.sequence_log_probs(logits, labels, shifted)


def _preference(
    config: LmConfig,
    model: Tensor,
    reference: Tensor,
    pair: PairBatch,
    torch: ModuleType,
    device: str,
) -> tuple[Tensor, Tensor]:
    settings = config.preference
    if settings is None:
        raise TrainingError("the preference table is missing")
    chosen = _sequence(model, torch, pair.chosen, device)
    rejected = _sequence(model, torch, pair.rejected, device)
    with torch.no_grad():
        if settings.reference == "adapter-disabled":
            with model.disable_adapter():
                base = (
                    _sequence(model, torch, pair.chosen, device),
                    _sequence(model, torch, pair.rejected, device),
                )
        else:
            base = (
                _sequence(reference, torch, pair.chosen, device),
                _sequence(reference, torch, pair.rejected, device),
            )
    loss, _, accuracy = tl.preference_loss(
        chosen, rejected, base[0], base[1], beta=settings.beta, variant=settings.loss
    )
    return loss, accuracy


def _epoch_items(
    config: LmConfig, data: TrainingData, pad: int, epoch: int
) -> list[Batch | PairBatch]:
    size = config.training.batch_size
    if config.method == "dpo":
        found = pair_batches(data.train_pairs, size, pad_id=pad, seed=config.seed, epoch=epoch)
        return [*found]
    found_batches = batches(
        data.train,
        size,
        pad_id=pad,
        seed=config.seed,
        epoch=epoch,
        pack=config.data.packing,
        max_length=config.data.max_length,
    )
    return [*found_batches]


def _validate(
    config: LmConfig,
    data: TrainingData,
    loss_of: Callable[[Batch | PairBatch], Tensor],
    pad: int,
    torch: ModuleType,
) -> dict[str, float]:
    size = config.training.batch_size
    if config.method == "dpo":
        found = pair_batches(data.validation_pairs, size, pad_id=pad, seed=0, epoch=0)
        items: list[Batch | PairBatch] = [*found]
    else:
        items = [*batches(data.validation, size, pad_id=pad, seed=0, epoch=0)]
    if not items:
        return {}
    with torch.no_grad():
        values = [float(loss_of(item)) for item in items]
    return {"loss": sum(values) / len(values)}


def _load_extras(config: LmConfig, torch: ModuleType, device: str) -> tuple[Tensor, Tensor]:
    base = config.base_model
    teacher = None
    if config.distillation is not None and config.distillation.teacher_model is not None:
        found = config.distillation.teacher_model
        teacher = _frozen(_load_model(config, found.repository, found.revision, torch).to(device))
    reference = None
    if config.preference is not None and config.preference.reference == "frozen-copy":
        reference = _frozen(_load_model(config, base.repository, base.revision, torch).to(device))
    return teacher, reference


def _fit(
    config: LmConfig,
    model: Tensor,
    data: TrainingData,
    pad: int,
    loss_of: Callable[[Batch | PairBatch], Tensor],
    torch: ModuleType,
    device: str,
) -> tuple[int, float]:
    transformers = importlib.import_module("transformers")
    settings = config.training
    parameters = [item for item in model.parameters() if item.requires_grad]
    optimizer = torch.optim.AdamW(
        parameters, lr=settings.learning_rate, weight_decay=settings.weight_decay
    )
    per_epoch = -(-len(_epoch_items(config, data, pad, 0)) // settings.gradient_accumulation)
    total = per_epoch * settings.epochs
    scheduler = transformers.get_scheduler(
        settings.scheduler,
        optimizer,
        num_warmup_steps=int(settings.warmup_ratio * total),
        num_training_steps=total,
    )
    amp = torch.autocast(
        device_type=device, dtype=torch.bfloat16, enabled=settings.bf16 and device == "cuda"
    )
    model.train()
    steps = 0
    last = 0.0
    for epoch in range(settings.epochs):
        losses: list[float] = []
        items = _epoch_items(config, data, pad, epoch)
        for position, item in enumerate(items, start=1):
            with amp:
                loss = loss_of(item)
            (loss / settings.gradient_accumulation).backward()
            losses.append(float(loss))
            if position % settings.gradient_accumulation == 0 or position == len(items):
                torch.nn.utils.clip_grad_norm_(parameters, settings.max_grad_norm)
                optimizer.step()
                scheduler.step()
                optimizer.zero_grad()
                steps += 1
        last = sum(losses) / len(losses) if losses else 0.0
    return steps, last


def train(config: LmConfig, out: Path) -> RunOutcome:
    torch = importlib.import_module("torch")
    transformers = importlib.import_module("transformers")
    started = time.monotonic()
    device = "cuda" if torch.cuda.is_available() else "cpu"
    base = config.base_model
    hub = transformers.AutoTokenizer.from_pretrained(base.repository, revision=base.revision)
    tokenizer = HubTokenizer(hub)
    data = build_training_data(config, load_dataset(config), tokenizer)
    model = _adapters(config, _load_model(config, base.repository, base.revision, torch))
    if config.quantization is None:
        model.to(device)
    if config.training.gradient_checkpointing:
        model.gradient_checkpointing_enable()
        model.enable_input_require_grads()
    teacher, reference = _load_extras(config, torch, device)

    def loss_of(item: Batch | PairBatch) -> Tensor:
        if isinstance(item, PairBatch):
            return _preference(config, model, reference, item, torch, device)[0]
        return _supervised(config, model, teacher, item, torch, device)

    steps, last = _fit(config, model, data, tokenizer.pad_id, loss_of, torch, device)
    model.eval()
    validation = _validate(config, data, loss_of, tokenizer.pad_id, torch)
    target = out / ("adapter" if config.lora is not None else "model")
    model.save_pretrained(target)
    hub.save_pretrained(target)
    seconds = time.monotonic() - started
    return RunOutcome(
        steps, config.training.epochs, last, validation, seconds, device, (target.name,)
    )
