import hashlib
import re
import subprocess
import tomllib
from dataclasses import dataclass
from pathlib import Path

from ..provenance import IDENTIFIER
from ..strict import Problems, Section
from .config import REPOSITORY, license_of, revision_of

GGUF_SCHEMA = 1
COMMIT = re.compile(r"[0-9a-f]{40}")
CONVERTER_URL = re.compile(
    r"https://[A-Za-z0-9.\-]{1,100}/[A-Za-z0-9._\-]{1,100}/[A-Za-z0-9._\-]{1,100}"
)
SCRIPT_PATH = re.compile(r"[A-Za-z0-9_.\-]+(/[A-Za-z0-9_.\-]+){0,6}\.py")
PROGRAM = re.compile(r"[A-Za-z0-9_.+\-/]{1,200}")
OUTTYPES = ("f32", "f16", "bf16", "q8_0")
QUANTIZATIONS = (
    "F32",
    "F16",
    "BF16",
    "Q8_0",
    "Q6_K",
    "Q5_K_M",
    "Q5_K_S",
    "Q4_K_M",
    "Q4_K_S",
    "Q4_0",
    "Q3_K_M",
    "Q2_K",
)
NATIVE_OUTTYPES = {"f32": "F32", "f16": "F16", "bf16": "BF16", "q8_0": "Q8_0"}
MAXIMUM_CONFIG_BYTES = 65_536
MAXIMUM_SCRIPT_BYTES = 8_388_608
EXAMPLE_PIN_NOTE = (
    "The pin in the example configuration was read on 2026-12-18 and must be verified again "
    "when it is used."
)
LICENSE_NOTICES = (
    "Apache-2.0 section 4 requires, at minimum: giving recipients a copy of the Apache-2.0 "
    "license; keeping the copyright, patent, trademark and attribution notices and any NOTICE "
    "content; and marking modified files with prominent notices that they were changed."
)


class GgufError(ValueError):
    pass


@dataclass(frozen=True)
class Converter:
    repository: str
    commit: str
    script: str
    blob: str
    license: str
    python: str
    quantize: str


@dataclass(frozen=True)
class GgufModel:
    directory: Path
    output: Path
    outtype: str
    quantization: str


@dataclass(frozen=True)
class GgufBase:
    repository: str
    revision: str
    license: str


@dataclass(frozen=True)
class GgufConfig:
    name: str
    converter: Converter
    model: GgufModel
    base: GgufBase


def blob_id(data: bytes) -> str:
    return hashlib.sha1(b"blob %d\0" % len(data) + data, usedforsecurity=False).hexdigest()


def _converter(root: Section) -> Converter:
    table = root.table("converter")
    url = table.pattern("repository", CONVERTER_URL, "an https repository URL")
    commit = table.text("commit")
    if commit and not COMMIT.fullmatch(commit):
        table.problems.add(
            f"{table.name('commit')} must be a full 40-character lowercase commit id, "
            "never a branch, a tag or an abbreviation"
        )
        commit = ""
    blob = table.text("blob")
    if blob and not COMMIT.fullmatch(blob):
        table.problems.add(f"{table.name('blob')} must be a 40-character lowercase git blob id")
        blob = ""
    script = table.pattern("script", SCRIPT_PATH, "a relative path to a Python file")
    if ".." in script.split("/"):
        table.problems.add(f"{table.name('script')} must not contain ..")
    return Converter(
        url,
        commit,
        script,
        blob,
        license_of(table),
        _program(table, "python", "python3"),
        _program(table, "quantize", "llama-quantize"),
    )


def _program(table: Section, key: str, default: str) -> str:
    found = table.optional_text(key, limit=200)
    if found is None:
        return default
    if not PROGRAM.fullmatch(found) or found.startswith("-"):
        table.problems.add(f"{table.name(key)} must be a program name or path")
        return default
    return found


def _model(root: Section, base: Path) -> GgufModel:
    table = root.table("model")
    outtype = table.choice("outtype", OUTTYPES)
    quantization = table.choice("quantization", QUANTIZATIONS)
    directory = Path(table.text("directory", limit=1_024))
    output = Path(table.text("output", limit=1_024))
    if output.suffix != ".gguf":
        table.problems.add(f"{table.name('output')} must end with .gguf")
    return GgufModel(
        directory if directory.is_absolute() else base / directory,
        output if output.is_absolute() else base / output,
        outtype,
        quantization,
    )


def parse_gguf_config(raw: object, directory: Path) -> GgufConfig:
    problems = Problems()
    root = Section(raw, "", problems)
    schema = root.integer("schema")
    if root.has("schema") and schema != GGUF_SCHEMA:
        problems.add(f"schema is {schema}, this reader supports {GGUF_SCHEMA}")
    name = root.pattern("name", IDENTIFIER, "a plain name")
    converter = _converter(root)
    model = _model(root, directory)
    table = root.table("base_model")
    base = GgufBase(
        table.pattern("repository", REPOSITORY, "a Hugging Face repository such as owner/name"),
        revision_of(table),
        license_of(table),
    )
    root.finish()
    problems.raise_if_any(GgufError)
    return GgufConfig(name, converter, model, base)


def load_gguf_config(path: Path) -> GgufConfig:
    try:
        if path.stat().st_size > MAXIMUM_CONFIG_BYTES:
            raise GgufError(f"{path} is larger than {MAXIMUM_CONFIG_BYTES} bytes")
        raw = tomllib.loads(path.read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as error:
        raise GgufError(f"{path} cannot be read: {error}") from error
    return parse_gguf_config(raw, path.resolve().parent)


def check_converter(config: GgufConfig, path: Path) -> str:
    try:
        if path.stat().st_size > MAXIMUM_SCRIPT_BYTES:
            raise GgufError(f"{path} is larger than {MAXIMUM_SCRIPT_BYTES} bytes")
        found = blob_id(path.read_bytes())
    except OSError as error:
        raise GgufError(f"{path} cannot be read: {error}") from error
    if found != config.converter.blob:
        raise GgufError(
            f"{path} has the git blob id {found}, but the configuration pins "
            f"{config.converter.blob} for commit {config.converter.commit}"
        )
    return found


def converter_argv(config: GgufConfig, script: Path) -> list[str]:
    model = config.model
    intermediate = model.output if _skips_quantize(config) else _intermediate(model)
    return [
        config.converter.python,
        str(script),
        str(model.directory),
        "--outfile",
        str(intermediate),
        "--outtype",
        model.outtype,
    ]


def quantize_argv(config: GgufConfig) -> list[str] | None:
    if _skips_quantize(config):
        return None
    model = config.model
    return [
        config.converter.quantize,
        str(_intermediate(model)),
        str(model.output),
        model.quantization,
    ]


def _skips_quantize(config: GgufConfig) -> bool:
    return NATIVE_OUTTYPES[config.model.outtype] == config.model.quantization


def _intermediate(model: GgufModel) -> Path:
    return model.output.with_name(f"{model.output.stem}.{model.outtype}.gguf")


def notice_text(config: GgufConfig) -> str:
    base = config.base
    return "\n".join(
        [
            f"{config.name}: a GGUF export derived from {base.repository} at revision "
            f"{base.revision}, which is licensed {base.license}.",
            "",
            f"The conversion used the script {config.converter.script} from "
            f"{config.converter.repository} at commit {config.converter.commit} "
            f"(license {config.converter.license}), and the quantization "
            f"{config.model.quantization}.",
            "",
            "The weights were converted and quantized, so this file is a modified form of the "
            "base model and says so here.",
            LICENSE_NOTICES,
            "Ship the license text and the notices of the base model with the file. This license "
            "grants no trademark rights: name the base model and its revision as lineage and do "
            "not present the file as an official release. See "
            "docs/third-party-models.md#redistribute-bundle-or-publish-our-own-derivatives.",
            "",
        ]
    )


def run_export(config: GgufConfig, script: Path) -> list[list[str]]:
    check_converter(config, script)
    if not config.model.directory.is_dir():
        raise GgufError(f"{config.model.directory} is not a directory")
    config.model.output.parent.mkdir(parents=True, exist_ok=True)
    steps = [converter_argv(config, script)]
    quantize = quantize_argv(config)
    if quantize is not None:
        steps.append(quantize)
    for argv in steps:
        completed = subprocess.run(argv, shell=False, check=False, stdin=subprocess.DEVNULL)
        if completed.returncode != 0:
            raise GgufError(f"{argv[0]} exited with {completed.returncode}")
    return steps
