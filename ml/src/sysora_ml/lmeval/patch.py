import re
from collections.abc import Collection
from dataclasses import dataclass

MAXIMUM_PATCH_BYTES = 1_048_576
MAXIMUM_PATCH_PATHS = 256
SAFE_PATH = re.compile(r"[A-Za-z0-9._+@=,~\-]+(?:/[A-Za-z0-9._+@=,~\-]+)*")
GIT_HEADER = re.compile(r"diff --git (?P<old>\S+) (?P<new>\S+)")
FILE_HEADER = re.compile(r"(?:---|\+\+\+) (?P<path>[^\t]*)(?:\t.*)?")
MOVE_HEADER = re.compile(r"(?:rename|copy) (?:from|to) (?P<path>.+)")
SYMLINK_MODE = re.compile(
    r"(?:old mode|new mode|new file mode|deleted file mode) 120000"
    r"|index [0-9a-f]+\.\.[0-9a-f]+ 120000"
)
NULL_DEVICE = "/dev/null"
PREFIXES = ("a/", "b/")


class PatchRefusedError(ValueError):
    pass


@dataclass(frozen=True)
class PatchInfo:
    paths: tuple[str, ...]


def safe_path(path: str) -> str:
    if path.startswith("/"):
        raise PatchRefusedError(f"the path {path!r} is absolute")
    if not SAFE_PATH.fullmatch(path):
        raise PatchRefusedError(f"the path {path!r} has characters that are not allowed")
    for part in path.split("/"):
        if part in {".", ".."}:
            raise PatchRefusedError(f"the path {path!r} leaves the workspace")
        if part.lower() == ".git":
            raise PatchRefusedError(f"the path {path!r} touches .git")
    return path


def _prefixed(path: str) -> str:
    if not path.startswith(PREFIXES):
        raise PatchRefusedError(f"the path {path!r} does not start with a/ or b/")
    return safe_path(path[2:])


def _line_paths(line: str) -> list[str]:
    git = GIT_HEADER.fullmatch(line)
    if line.startswith("diff --git "):
        if git is None:
            raise PatchRefusedError("a diff header has a path that cannot be read safely")
        return [_prefixed(git["old"]), _prefixed(git["new"])]
    header = FILE_HEADER.fullmatch(line)
    if header is not None:
        path = header["path"]
        return [] if path == NULL_DEVICE else [_prefixed(path)]
    move = MOVE_HEADER.fullmatch(line)
    if move is not None:
        return [safe_path(move["path"])]
    return []


def inspect_patch(text: str, protected: Collection[str] = ()) -> PatchInfo:
    if not text.strip():
        raise PatchRefusedError("the patch is empty")
    if len(text.encode("utf-8", errors="replace")) > MAXIMUM_PATCH_BYTES:
        raise PatchRefusedError(f"the patch is larger than {MAXIMUM_PATCH_BYTES} bytes")
    if "\0" in text:
        raise PatchRefusedError("the patch holds a NUL character")
    found: dict[str, None] = {}
    for raw in text.split("\n"):
        line = raw.removesuffix("\r")
        if SYMLINK_MODE.fullmatch(line):
            raise PatchRefusedError("the patch creates or changes a symbolic link")
        if line.startswith(("GIT binary patch", "Binary files ")):
            raise PatchRefusedError("the patch holds binary data")
        for path in _line_paths(line):
            found[path] = None
    if len(found) > MAXIMUM_PATCH_PATHS:
        raise PatchRefusedError(f"the patch touches more than {MAXIMUM_PATCH_PATHS} files")
    guarded = set(protected)
    blocked = sorted(path for path in found if path in guarded)
    if blocked:
        raise PatchRefusedError(f"the patch touches the protected path {blocked[0]!r}")
    return PatchInfo(tuple(found))
