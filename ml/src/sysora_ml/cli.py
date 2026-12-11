import argparse
import sys
from collections.abc import Sequence
from pathlib import Path

from . import fixture
from .pack import verify


def main(arguments: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="sysora-ml", description="Sysora model pack tooling")
    commands = parser.add_subparsers(dest="command", required=True)
    contract = commands.add_parser("fixture", help="write the pack used to test the Rust loader")
    contract.add_argument("--out", type=Path, required=True)
    check = commands.add_parser("verify", help="verify the digests of a pack")
    check.add_argument("pack", type=Path)
    options = parser.parse_args(arguments)
    if options.command == "fixture":
        fixture.write(options.out)
        sys.stdout.write(f"wrote {options.out}\n")
        return 0
    problems = verify(options.pack)
    for problem in problems:
        sys.stdout.write(f"rejected {problem.model or '-'}: {problem.message}\n")
    if not problems:
        sys.stdout.write("every model verified\n")
    return 1 if problems else 0
