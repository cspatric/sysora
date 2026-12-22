import argparse
import sys
from pathlib import Path

from .data import check_data
from .model import CardError
from .parse import parse_document, read_document
from .render import render_card

USAGE_ERROR = 2
PROBLEMS = 1


def register(parser: argparse.ArgumentParser) -> None:
    commands = parser.add_subparsers(dest="card_command", required=True)
    validate = commands.add_parser("validate", help="check a data card, and the data it describes")
    validate.add_argument("card", type=Path, metavar="CARD")
    validate.add_argument(
        "--data",
        type=Path,
        metavar="DIR",
        help="also check that the card matches the runs or trajectory files in DIR",
    )
    render = commands.add_parser("render", help="print a valid data card as Markdown")
    render.add_argument("card", type=Path, metavar="CARD")


def _validate(options: argparse.Namespace) -> int:
    card, problems = parse_document(read_document(options.card))
    if card is not None and options.data is not None:
        problems = [*problems, *check_data(card, options.data)]
    for problem in problems:
        sys.stdout.write(f"{options.card}: {problem}\n")
    if problems:
        return PROBLEMS
    sys.stdout.write(f"{options.card}: ok\n")
    return 0


def _render(options: argparse.Namespace) -> int:
    card, problems = parse_document(read_document(options.card))
    if card is None or problems:
        for problem in problems:
            sys.stderr.write(f"{options.card}: {problem}\n")
        return PROBLEMS
    sys.stdout.write(render_card(card) + "\n")
    return 0


def run(options: argparse.Namespace) -> int:
    try:
        if options.card_command == "validate":
            return _validate(options)
        return _render(options)
    except (CardError, OSError) as error:
        sys.stderr.write(f"error: {error}\n")
        return USAGE_ERROR
