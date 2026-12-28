import argparse

from ..lmeval import command as evaluation
from . import entry, gguf_command


def register(parser: argparse.ArgumentParser) -> None:
    commands = parser.add_subparsers(dest="lm_command", required=True)
    for method, text in entry.METHOD_HELP.items():
        entry.register(commands.add_parser(method, help=text))
    evaluate = commands.add_parser(
        "eval", help="score attempts by running their patches against hidden tests"
    )
    evaluation.register(evaluate)
    export = commands.add_parser("gguf", help="plan or run a pinned GGUF export")
    gguf_command.register(export)


def run(options: argparse.Namespace) -> int:
    if options.lm_command == "eval":
        return evaluation.run(options)
    if options.lm_command == "gguf":
        return gguf_command.run(options)
    return entry.run(options)
