import json
import math
import struct
from collections.abc import Mapping
from dataclasses import dataclass

ALIGNMENT = 8
HEADER_LENGTH = struct.Struct("<Q")
F32_BYTES = 4


class SafetensorsError(ValueError):
    pass


@dataclass(frozen=True)
class Tensor:
    shape: tuple[int, ...]
    values: tuple[float, ...]

    def __post_init__(self) -> None:
        if any(dimension <= 0 for dimension in self.shape):
            raise SafetensorsError(f"shape {self.shape} has an empty dimension")
        if math.prod(self.shape) != len(self.values):
            raise SafetensorsError(
                f"shape {self.shape} needs {math.prod(self.shape)} values, got {len(self.values)}"
            )

    def to_bytes(self) -> bytes:
        try:
            return struct.pack(f"<{len(self.values)}f", *self.values)
        except (OverflowError, struct.error) as error:
            raise SafetensorsError(f"a value does not fit in f32: {error}") from error


def dumps(tensors: Mapping[str, Tensor]) -> bytes:
    header: dict[str, dict[str, object]] = {}
    chunks: list[bytes] = []
    offset = 0
    for name in sorted(tensors):
        data = tensors[name].to_bytes()
        header[name] = {
            "dtype": "F32",
            "shape": list(tensors[name].shape),
            "data_offsets": [offset, offset + len(data)],
        }
        chunks.append(data)
        offset += len(data)
    encoded = json.dumps(header, separators=(",", ":")).encode("utf-8")
    encoded += b" " * (-len(encoded) % ALIGNMENT)
    return HEADER_LENGTH.pack(len(encoded)) + encoded + b"".join(chunks)


def loads(blob: bytes) -> dict[str, Tensor]:
    if len(blob) < HEADER_LENGTH.size:
        raise SafetensorsError("the file is shorter than its length prefix")
    (length,) = HEADER_LENGTH.unpack_from(blob)
    start = HEADER_LENGTH.size
    end = start + length
    if end > len(blob):
        raise SafetensorsError("the header is longer than the file")
    try:
        header = json.loads(blob[start:end].decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise SafetensorsError(f"the header is not valid JSON: {error}") from error
    data = blob[end:]
    tensors: dict[str, Tensor] = {}
    for name, entry in header.items():
        if name == "__metadata__":
            continue
        if entry.get("dtype") != "F32":
            raise SafetensorsError(f"{name} is {entry.get('dtype')}, only F32 is supported")
        first, last = entry["data_offsets"]
        chunk = data[first:last]
        count = len(chunk) // F32_BYTES
        if count * F32_BYTES != len(chunk):
            raise SafetensorsError(f"{name} does not hold whole f32 values")
        tensors[name] = Tensor(tuple(entry["shape"]), struct.unpack(f"<{count}f", chunk))
    return tensors
