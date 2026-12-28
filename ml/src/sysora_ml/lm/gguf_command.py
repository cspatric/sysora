import argparse
import json
import sys
from pathlib import Path

from .gguf import (
    EXAMPLE_PIN_NOTE,
    GgufError,
    check_converter,
    converter_argv,
    load_gguf_config,
    notice_text,
    quantize_argv,
    run_export,
)

USAGE_ERROR = 2


def register(parser: argparse.ArgumentParser) -> None:
    parser.add_argument("--config", type=Path, required=True, metavar="FILE")
    parser.add_argument(
        "--dry-run", action="store_true", help="print the argv lists and run nothing"
    )
    parser.add_argument(
        "--converter-path", type=Path, metavar="PATH", help="a local copy of the pinned converter"
    )


def _execute(options: argparse.Namespace) -> int:
    config = load_gguf_config(options.config)
    script = options.converter_path
    if script is None and not options.dry_run:
        raise GgufError("an export needs --converter-path, nothing is downloaded")
    shown = script if script is not None else Path(config.converter.script)
    if script is not None:
        sys.stdout.write(
            f"converter copy matches the pinned blob id {check_converter(config, script)}\n"
        )
    else:
        sys.stdout.write("converter copy not checked, pass --converter-path\n")
    if not options.dry_run:
        for argv in run_export(config, script):
            sys.stdout.write(json.dumps(argv) + "\n")
        sys.stdout.write(notice_text(config))
        return 0
    sys.stdout.write("dry run: nothing was executed\n")
    sys.stdout.write(json.dumps(converter_argv(config, shown)) + "\n")
    quantize = quantize_argv(config)
    if quantize is not None:
        sys.stdout.write(json.dumps(quantize) + "\n")
    sys.stdout.write(f"{EXAMPLE_PIN_NOTE}\n")
    sys.stdout.write(notice_text(config))
    return 0


def run(options: argparse.Namespace) -> int:
    try:
        return _execute(options)
    except (ValueError, OSError) as error:
        sys.stderr.write(f"error: {error}\n")
        return USAGE_ERROR
