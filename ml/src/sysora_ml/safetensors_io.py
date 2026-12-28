import json
import math
import struct
from collections.abc import Mapping
from dataclasses import dataclass

ALIGNMENT = 8
HEADER_LENGTH = struct.Struct("<Q")
F32_BYTES = 4
DTYPE_CODES = {"F32": "f", "F16": "e"}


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

    def to_bytes(self, dtype: str = "F32") -> bytes:
        code = DTYPE_CODES.get(dtype)
        if code is None:
            raise SafetensorsError(f"cannot write dtype {dtype}")
        try:
            return struct.pack(f"<{len(self.values)}{code}", *self.values)
        except (OverflowError, struct.error) as error:
            raise SafetensorsError(f"a value does not fit in {dtype}: {error}") from error


def dumps(tensors: Mapping[str, Tensor], dtype: str = "F32") -> bytes:
    header: dict[str, dict[str, object]] = {}
    chunks: list[bytes] = []
    offset = 0
    for name in sorted(tensors):
        data = tensors[name].to_bytes(dtype)
        header[name] = {
            "dtype": dtype,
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
