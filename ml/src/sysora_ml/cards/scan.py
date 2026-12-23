import re
from collections import Counter
from collections.abc import Mapping

from ..privacy import CREDENTIAL, EMAIL, HOME_PATH, IP_ADDRESS, KINDS, PRIVATE_KEY, find

LABELS = {
    CREDENTIAL: "a secret-looking token",
    PRIVATE_KEY: "a private key block",
    EMAIL: "an e-mail address",
    IP_ADDRESS: "an IP address outside the documentation ranges",
    HOME_PATH: "an absolute home path",
}
MAXIMUM_DEPTH = 32
PLAIN_KEY = re.compile(r"[A-Za-z0-9_.\-]{1,64}")


def _text(value: str, path: str, problems: list[str]) -> None:
    counts = Counter(match.kind for match in find(value))
    for kind in KINDS:
        if counts[kind]:
            times = f" ({counts[kind]} times)" if counts[kind] > 1 else ""
            problems.append(f"{path or 'the card'} contains {LABELS[kind]}{times}")


def _walk(value: object, path: str, problems: list[str], depth: int) -> None:
    if depth > MAXIMUM_DEPTH:
        problems.append(f"{path or 'the card'} nests too deeply to scan")
    elif isinstance(value, str):
        _text(value, path, problems)
    elif isinstance(value, Mapping):
        for key, item in value.items():
            name = str(key) if PLAIN_KEY.fullmatch(str(key)) else "<key>"
            _walk(item, f"{path}.{name}" if path else name, problems, depth + 1)
    elif isinstance(value, list):
        for index, item in enumerate(value):
            _walk(item, f"{path}[{index}]", problems, depth + 1)


def scan_document(document: object) -> list[str]:
    problems: list[str] = []
    _walk(document, "", problems, 0)
    return problems
