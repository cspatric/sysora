import os
import shutil
from pathlib import Path

MAXIMUM_FILES = 2_000
MAXIMUM_BYTES = 16 * 1_048_576
FORBIDDEN_PARTS = frozenset({".git"})


class TreeError(ValueError):
    pass


def scan_tree(root: Path) -> list[str]:
    if not root.is_dir() or root.is_symlink():
        raise TreeError(f"{root} is not a directory")
    found: list[str] = []
    total = 0
    for current, directories, files in os.walk(root, followlinks=False):
        base = Path(current)
        for name in [*directories, *files]:
            entry = base / name
            relative = entry.relative_to(root)
            if entry.is_symlink():
                raise TreeError(f"{relative} is a symbolic link, which a task cannot hold")
            if name.lower() in FORBIDDEN_PARTS:
                raise TreeError(f"{relative} is a .git entry, which a task cannot hold")
        directories.sort()
        for name in sorted(files):
            entry = base / name
            if not entry.is_file():
                raise TreeError(f"{entry.relative_to(root)} is not a regular file")
            total += entry.stat().st_size
            found.append(entry.relative_to(root).as_posix())
            if len(found) > MAXIMUM_FILES:
                raise TreeError(f"{root} holds more than {MAXIMUM_FILES} files")
            if total > MAXIMUM_BYTES:
                raise TreeError(f"{root} holds more than {MAXIMUM_BYTES} bytes")
    return sorted(found)


def copy_tree(source: Path, target: Path) -> list[str]:
    files = scan_tree(source)
    target.mkdir(parents=True, exist_ok=True)
    for relative in files:
        destination = target / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source / relative, destination)
        shutil.copymode(source / relative, destination)
    return files
