import json
from collections.abc import Iterator
from typing import Any, BinaryIO, NoReturn

DISCARD_CHUNK = 65_536


class JsonLineError(ValueError):
    pass


def _no_duplicates(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    found: dict[str, Any] = {}
    for key, value in pairs:
        if key in found:
            raise JsonLineError("repeats a key in one object")
        found[key] = value
    return found


def _no_constants(name: str) -> NoReturn:
    raise JsonLineError(f"holds the constant {name}, which JSON does not have")


def strict_loads(data: bytes) -> object:
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError as error:
        raise JsonLineError("is not valid UTF-8") from error
    try:
        return json.loads(text, object_pairs_hook=_no_duplicates, parse_constant=_no_constants)
    except json.JSONDecodeError as error:
        raise JsonLineError(f"is not valid JSON: {error.msg}") from error
    except RecursionError as error:
        raise JsonLineError("nests too deeply") from error


def bounded_lines(stream: BinaryIO, limit: int) -> Iterator[tuple[int, bytes | None]]:
    number = 0
    while True:
        chunk = stream.readline(limit + 2)
        if not chunk:
            return
        number += 1
        body = chunk.rstrip(b"\r\n")
        if len(body) > limit:
            while chunk and not chunk.endswith(b"\n"):
                chunk = stream.readline(DISCARD_CHUNK)
            yield number, None
        elif body.strip():
            yield number, body
