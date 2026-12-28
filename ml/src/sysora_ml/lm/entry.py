import argparse
import json
import sys
from pathlib import Path

from .backend import BackendUnavailableError, ensure_available
from .config import ConfigError, LmConfig, load_config
from .plan import build_plan, render_plan
from .report import RunOutcome, check_outputs, model_card, report_document, write_outputs

USAGE_ERROR = 2
METHOD_HELP = {
    "sft": "supervised fine-tuning on gated trajectories",
    "qlora": "supervised fine-tuning with a 4-bit base model and LoRA adapters",
    "distill": "knowledge distillation from teacher outputs or teacher logits",
    "dpo": "preference optimization with the sigmoid or the IPO loss",
}


def register(parser: argparse.ArgumentParser) -> None:
    parser.add_argument("--config", type=Path, required=True, metavar="FILE")
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="validate the configuration and the data, print the plan and import nothing heavy",
    )
    parser.add_argument(
        "--out", type=Path, metavar="DIR", help="where report.json and MODEL_CARD.md go"
    )
    parser.add_argument("--format", choices=("text", "json"), default="text")


def _train(config: LmConfig, out: Path) -> RunOutcome:
    from . import torch_train

    return torch_train.train(config, out)


def _execute(options: argparse.Namespace) -> int:
    config = load_config(options.config, options.lm_command, dry_run=options.dry_run)
    plan = build_plan(config)
    outcome: RunOutcome | None = None
    if not options.dry_run:
        if options.out is None:
            raise ConfigError("a training run needs --out DIR")
        check_outputs(options.out)
        ensure_available(config)
        outcome = _train(config, options.out)
    report = report_document(config, plan, outcome)
    if options.out is not None:
        write_outputs(options.out, report, model_card(config, plan, outcome))
    if options.format == "json":
        sys.stdout.write(json.dumps(report, indent=2, sort_keys=True) + "\n")
    else:
        sys.stdout.write(render_plan(plan, dry_run=options.dry_run))
        sys.stdout.write(f"{report['statement']}\n")
    return 0


def run(options: argparse.Namespace) -> int:
    try:
        return _execute(options)
    except (ValueError, OSError, BackendUnavailableError) as error:
        sys.stderr.write(f"error: {error}\n")
        return USAGE_ERROR
