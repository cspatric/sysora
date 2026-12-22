import random
from collections.abc import Sequence
from dataclasses import dataclass

from .examples import Example, Preference


class BatchingError(ValueError):
    pass


@dataclass(frozen=True)
class Batch:
    input_ids: tuple[tuple[int, ...], ...]
    attention_mask: tuple[tuple[int, ...], ...]
    loss_mask: tuple[tuple[int, ...], ...]
    position_ids: tuple[tuple[int, ...], ...]
    weights: tuple[float, ...]


@dataclass(frozen=True)
class PairBatch:
    chosen: Batch
    rejected: Batch


@dataclass(frozen=True)
class Row:
    input_ids: tuple[int, ...]
    loss_mask: tuple[int, ...]
    position_ids: tuple[int, ...]
    weight: float


def epoch_order(count: int, seed: int, epoch: int) -> list[int]:
    if count < 0 or epoch < 0:
        raise BatchingError("the count and the epoch must not be negative")
    order = list(range(count))
    random.Random(f"{seed}/{epoch}").shuffle(order)
    return order


def single_row(example: Example) -> Row:
    return Row(
        example.input_ids,
        example.loss_mask,
        tuple(range(example.length)),
        example.weight,
    )


def pack_rows(examples: Sequence[Example], max_length: int) -> list[Row]:
    rows: list[Row] = []
    ids: list[int] = []
    mask: list[int] = []
    positions: list[int] = []
    for example in examples:
        if example.length > max_length:
            raise BatchingError(f"{example.id} is longer than {max_length} tokens")
        if ids and len(ids) + example.length > max_length:
            rows.append(Row(tuple(ids), tuple(mask), tuple(positions), 1.0))
            ids, mask, positions = [], [], []
        ids.extend(example.input_ids)
        mask.extend(example.loss_mask)
        positions.extend(range(example.length))
    if ids:
        rows.append(Row(tuple(ids), tuple(mask), tuple(positions), 1.0))
    return rows


def packed_row_count(lengths: Sequence[int], max_length: int) -> int:
    rows = 0
    used = 0
    for length in lengths:
        if length > max_length:
            raise BatchingError(f"a sequence of {length} tokens does not fit in {max_length}")
        if rows == 0 or used + length > max_length:
            rows += 1
            used = 0
        used += length
    return rows


def _pad(values: tuple[int, ...], width: int, fill: int) -> tuple[int, ...]:
    return values + (fill,) * (width - len(values))


def collate(rows: Sequence[Row], pad_id: int) -> Batch:
    if not rows:
        raise BatchingError("a batch needs at least one row")
    width = max(len(row.input_ids) for row in rows)
    return Batch(
        input_ids=tuple(_pad(row.input_ids, width, pad_id) for row in rows),
        attention_mask=tuple(_pad((1,) * len(row.input_ids), width, 0) for row in rows),
        loss_mask=tuple(_pad(row.loss_mask, width, 0) for row in rows),
        position_ids=tuple(_pad(row.position_ids, width, 0) for row in rows),
        weights=tuple(row.weight for row in rows),
    )


def batches(
    examples: Sequence[Example],
    batch_size: int,
    *,
    pad_id: int,
    seed: int,
    epoch: int,
    pack: bool = False,
    max_length: int = 0,
) -> list[Batch]:
    if batch_size < 1:
        raise BatchingError("the batch size must be at least 1")
    ordered = [examples[index] for index in epoch_order(len(examples), seed, epoch)]
    if pack:
        if max_length < 1:
            raise BatchingError("packing needs the maximum length")
        rows = pack_rows(ordered, max_length)
    else:
        rows = [single_row(example) for example in ordered]
    return [
        collate(rows[start : start + batch_size], pad_id)
        for start in range(0, len(rows), batch_size)
    ]


def pair_batches(
    pairs: Sequence[Preference], batch_size: int, *, pad_id: int, seed: int, epoch: int
) -> list[PairBatch]:
    if batch_size < 1:
        raise BatchingError("the batch size must be at least 1")
    ordered = [pairs[index] for index in epoch_order(len(pairs), seed, epoch)]
    found: list[PairBatch] = []
    for start in range(0, len(ordered), batch_size):
        chunk = ordered[start : start + batch_size]
        found.append(
            PairBatch(
                collate([single_row(pair.chosen) for pair in chunk], pad_id),
                collate([single_row(pair.rejected) for pair in chunk], pad_id),
            )
        )
    return found


def steps_per_epoch(rows: int, batch_size: int, accumulation: int) -> int:
    if rows < 0 or batch_size < 1 or accumulation < 1:
        raise BatchingError(
            "the rows must not be negative, the batch size and accumulation at least 1"
        )
    per_step = batch_size * accumulation
    return -(-rows // per_step)
