import argparse
import sys
from pathlib import Path

from . import pack2_fixture
from .fixture import write

USAGE_ERROR = 2


def register(parser: argparse.ArgumentParser) -> None:
    commands = parser.add_subparsers(dest="architectures_command", required=True)
    fixture = commands.add_parser(
        "fixture", help="write the weights and expected outputs the Rust runtime is tested with"
    )
    fixture.add_argument("--out", type=Path, required=True, metavar="DIR")
    pack = commands.add_parser(
        "pack-fixture", help="write the schema 2 pack used to test the loader"
    )
    pack.add_argument("--out", type=Path, required=True, metavar="DIR")


def run(options: argparse.Namespace) -> int:
    try:
        if options.architectures_command == "pack-fixture":
            pack2_fixture.write(options.out)
        else:
            write(options.out)
    except OSError as error:
        sys.stderr.write(f"error: {error}\n")
        return USAGE_ERROR
    sys.stdout.write(f"wrote {options.out}\n")
    return 0
