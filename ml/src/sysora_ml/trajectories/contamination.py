import hashlib
import json
import re
import unicodedata
from collections import Counter
from collections.abc import Iterable, Sequence
from dataclasses import dataclass
from pathlib import Path

DEFAULT_NGRAM = 5
DEFAULT_THRESHOLD = 0.8
MAXIMUM_SHINGLED_CHARACTERS = 65_536
MAXIMUM_REFERENCE_LINE = 1_048_576
MAXIMUM_REFERENCES = 200_000
SHA256 = re.compile(r"[0-9a-f]{64}")
WORD = re.compile(r"\w+")
DIFF_MARKERS = ("diff --git ", "--- a/", "+++ b/", "@@ ")


class ReferenceFileError(ValueError):
    pass


def normalize(text: str) -> str:
    return " ".join(unicodedata.normalize("NFKC", text).casefold().split())


def is_diff(text: str) -> bool:
    return any(line.startswith(DIFF_MARKERS) for line in text.splitlines())


def normalize_patch(diff: str) -> str:
    body = [
        line[1:]
        for line in diff.splitlines()
        if line[:1] in {"+", "-"} and not line.startswith(("+++", "---"))
    ]
    return normalize("\n".join(body))


def views(text: str) -> tuple[str, ...]:
    found = [normalize(text)]
    if is_diff(text):
        found.append(normalize_patch(text))
    return tuple(view for view in dict.fromkeys(found) if view)


def digest(view: str) -> str:
    return hashlib.sha256(view.encode("utf-8")).hexdigest()


def shingles(view: str, size: int) -> frozenset[int]:
    words = WORD.findall(view[:MAXIMUM_SHINGLED_CHARACTERS])
    if len(words) < size:
        return frozenset()
    return frozenset(
        int.from_bytes(
            hashlib.blake2b(
                " ".join(words[start : start + size]).encode("utf-8"), digest_size=8
            ).digest(),
            "big",
        )
        for start in range(len(words) - size + 1)
    )


@dataclass(frozen=True)
class ReferenceEntry:
    id: str
    digests: frozenset[str]
    grams: tuple[frozenset[int], ...]


@dataclass(frozen=True)
class ContaminationMatch:
    reference: str
    how: str
    overlap: float


def _reference(line: str, number: int, size: int, where: Path) -> ReferenceEntry:
    try:
        document = json.loads(line)
    except json.JSONDecodeError as error:
        raise ReferenceFileError(f"{where}:{number} is not valid JSON: {error.msg}") from error
    if (
        not isinstance(document, dict)
        or not isinstance(document.get("id"), str)
        or not document["id"]
    ):
        raise ReferenceFileError(f"{where}:{number} needs an object with an id")
    unknown = set(document) - {"id", "text", "sha256"}
    if unknown:
        raise ReferenceFileError(f"{where}:{number} has keys that are not id, text or sha256")
    text, hashed = document.get("text"), document.get("sha256")
    if (text is None) == (hashed is None):
        raise ReferenceFileError(f"{where}:{number} needs exactly one of text and sha256")
    if hashed is not None:
        if not isinstance(hashed, str) or not SHA256.fullmatch(hashed):
            raise ReferenceFileError(
                f"{where}:{number} has a sha256 that is not 64 lowercase hex digits"
            )
        return ReferenceEntry(document["id"], frozenset({hashed}), ())
    if not isinstance(text, str):
        raise ReferenceFileError(f"{where}:{number} has a text that is not a string")
    parts = views(text)
    return ReferenceEntry(
        document["id"],
        frozenset(digest(view) for view in parts),
        tuple(grams for grams in (shingles(view, size) for view in parts) if grams),
    )


def load_references(path: Path, size: int = DEFAULT_NGRAM) -> list[ReferenceEntry]:
    entries: list[ReferenceEntry] = []
    with path.open("rb") as stream:
        number = 0
        while True:
            chunk = stream.readline(MAXIMUM_REFERENCE_LINE + 2)
            if not chunk:
                break
            number += 1
            if len(chunk) > MAXIMUM_REFERENCE_LINE + 1 and not chunk.endswith(b"\n"):
                raise ReferenceFileError(
                    f"{path}:{number} is longer than {MAXIMUM_REFERENCE_LINE} bytes"
                )
            line = chunk.decode("utf-8", errors="replace").strip()
            if not line:
                continue
            if len(entries) >= MAXIMUM_REFERENCES:
                raise ReferenceFileError(f"{path} has more than {MAXIMUM_REFERENCES} references")
            entries.append(_reference(line, number, size, path))
    return entries


class ReferenceIndex:
    def __init__(
        self,
        entries: Iterable[ReferenceEntry],
        size: int = DEFAULT_NGRAM,
        threshold: float = DEFAULT_THRESHOLD,
    ) -> None:
        if size < 1:
            raise ValueError("the n-gram size must be at least 1")
        if not 0.0 < threshold <= 1.0:
            raise ValueError("the overlap threshold must be above 0 and at most 1")
        self.size = size
        self.threshold = threshold
        self._digests: dict[str, str] = {}
        self._owners: list[tuple[str, int]] = []
        self._postings: dict[int, list[int]] = {}
        for entry in entries:
            for value in entry.digests:
                self._digests.setdefault(value, entry.id)
            for grams in entry.grams:
                position = len(self._owners)
                self._owners.append((entry.id, len(grams)))
                for gram in grams:
                    self._postings.setdefault(gram, []).append(position)

    def __len__(self) -> int:
        return len(self._owners) + len(self._digests)

    def match(self, text: str) -> ContaminationMatch | None:
        parts = views(text)
        for view in parts:
            owner = self._digests.get(digest(view))
            if owner is not None:
                return ContaminationMatch(owner, "same normalized text", 1.0)
        for view in parts:
            found = self._overlap(shingles(view, self.size))
            if found is not None:
                return found
        return None

    def _overlap(self, grams: frozenset[int]) -> ContaminationMatch | None:
        if not grams:
            return None
        shared: Counter[int] = Counter()
        for gram in grams:
            shared.update(self._postings.get(gram, ()))
        best: ContaminationMatch | None = None
        for position, count in shared.items():
            reference, size = self._owners[position]
            overlap = count / min(len(grams), size)
            if overlap >= self.threshold and (best is None or overlap > best.overlap):
                best = ContaminationMatch(reference, f"{self.size}-gram overlap", overlap)
        return best


def build_index(
    paths: Sequence[Path], size: int = DEFAULT_NGRAM, threshold: float = DEFAULT_THRESHOLD
) -> ReferenceIndex:
    entries: list[ReferenceEntry] = []
    for path in paths:
        entries.extend(load_references(path, size))
    return ReferenceIndex(entries, size, threshold)
