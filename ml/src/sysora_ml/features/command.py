import argparse
import sys
from pathlib import Path

from .golden import write

USAGE_ERROR = 2


def register(parser: argparse.ArgumentParser) -> None:
    commands = parser.add_subparsers(dest="features_command", required=True)
    golden = commands.add_parser("golden", help="write the golden vectors of the feature spec")
    golden.add_argument("--out", type=Path, required=True, metavar="FILE")


def run(options: argparse.Namespace) -> int:
    try:
        write(options.out)
    except OSError as error:
        sys.stderr.write(f"error: {error}\n")
        return USAGE_ERROR
    sys.stdout.write(f"wrote {options.out}\n")
    return 0
