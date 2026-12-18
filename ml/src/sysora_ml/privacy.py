import ipaddress
import re
from collections.abc import Callable, Iterator, Sequence
from dataclasses import dataclass

CREDENTIAL = "secret"
PRIVATE_KEY = "private-key"
EMAIL = "email"
IP_ADDRESS = "ip-address"
HOME_PATH = "home-path"
KINDS = (CREDENTIAL, PRIVATE_KEY, EMAIL, IP_ADDRESS, HOME_PATH)
PLACEHOLDER = "[REDACTED:{kind}]"
MINIMUM_COLONS = 2

DOCUMENTATION_V4 = tuple(
    ipaddress.IPv4Network(network)
    for network in ("192.0.2.0/24", "198.51.100.0/24", "203.0.113.0/24")
)
DOCUMENTATION_V6 = ipaddress.IPv6Network("2001:db8::/32")
ALLOWED_V4 = frozenset({ipaddress.IPv4Address("127.0.0.1"), ipaddress.IPv4Address(0)})
ALLOWED_V6 = frozenset(ipaddress.IPv6Address(address) for address in ("::1", "::"))

EMAIL_PATTERN = re.compile(
    r"[A-Za-z0-9._%+\-]{1,64}@[A-Za-z0-9\-]{1,63}(?:\.[A-Za-z0-9\-]{1,63}){1,8}", re.ASCII
)
IPV4_PATTERN = re.compile(r"(?<![\w.])\d{1,3}(?:\.\d{1,3}){3}(?!\w|\.\w)", re.ASCII)
IPV6_PATTERN = re.compile(r"(?<![\w:.])[0-9A-Fa-f:.]{3,45}(?![\w:.])", re.ASCII)
HOME_PATTERN = re.compile(
    r"(?<![\w.~\-])(?:/home|/Users)/[A-Za-z0-9._\-]{1,64}"
    r"|(?<!\w)[A-Za-z]:\\Users\\[A-Za-z0-9._\-]{1,64}",
    re.ASCII,
)
SECRET_PATTERNS = (
    re.compile(r"\bsk-[A-Za-z0-9_\-]{20,200}", re.ASCII),
    re.compile(r"\b(?:AKIA|ASIA|AGPA|AIDA|AROA|ANPA|ANVA|AIPA)[0-9A-Z]{16}\b", re.ASCII),
    re.compile(r"\bgh[pousr]_[A-Za-z0-9]{36,255}", re.ASCII),
    re.compile(r"\bgithub_pat_[A-Za-z0-9_]{22,255}", re.ASCII),
    re.compile(r"\bxox[abprs]-[A-Za-z0-9\-]{10,200}", re.ASCII),
    re.compile(
        r"\beyJ[A-Za-z0-9_\-]{8,2048}\.[A-Za-z0-9_\-]{8,2048}\.[A-Za-z0-9_\-]{8,2048}", re.ASCII
    ),
    re.compile(r"\bbearer[ \t]+[A-Za-z0-9._~+/=\-]{16,512}", re.ASCII | re.IGNORECASE),
    re.compile(
        r"\b(?:password|passwd|secret|api[_-]?key|access[_-]?key|auth[_-]?token|private[_-]?key)"
        r"[ \t]*[:=][ \t]*(?!\[REDACTED:)[^\s'\"]{6,200}",
        re.ASCII | re.IGNORECASE,
    ),
)
PEM_HEADER = re.compile(r"-----BEGIN [A-Z ]{0,40}PRIVATE KEY(?: BLOCK)?-----", re.ASCII)
PEM_END = "-----END "
PEM_CLOSE = "-----"


@dataclass(frozen=True)
class Match:
    kind: str
    start: int
    end: int


def _private_keys(text: str) -> Iterator[Match]:
    cursor = 0
    while True:
        header = PEM_HEADER.search(text, cursor)
        if header is None:
            return
        end = text.find(PEM_END, header.end())
        if end == -1:
            yield Match(PRIVATE_KEY, header.start(), len(text))
            return
        close = text.find(PEM_CLOSE, end + len(PEM_END))
        stop = len(text) if close == -1 else close + len(PEM_CLOSE)
        yield Match(PRIVATE_KEY, header.start(), stop)
        cursor = stop


def _secrets(text: str) -> Iterator[Match]:
    for pattern in SECRET_PATTERNS:
        for found in pattern.finditer(text):
            yield Match(CREDENTIAL, found.start(), found.end())


def _emails(text: str) -> Iterator[Match]:
    for found in EMAIL_PATTERN.finditer(text):
        yield Match(EMAIL, found.start(), found.end())


def _home_paths(text: str) -> Iterator[Match]:
    for found in HOME_PATTERN.finditer(text):
        yield Match(HOME_PATH, found.start(), found.end())


def _allowed_v4(address: ipaddress.IPv4Address) -> bool:
    return address in ALLOWED_V4 or any(address in network for network in DOCUMENTATION_V4)


def _allowed_v6(address: ipaddress.IPv6Address) -> bool:
    if address.ipv4_mapped is not None:
        return _allowed_v4(address.ipv4_mapped)
    return address in ALLOWED_V6 or address in DOCUMENTATION_V6


def _addresses(text: str) -> Iterator[Match]:
    for found in IPV4_PATTERN.finditer(text):
        try:
            address = ipaddress.IPv4Address(found.group())
        except ValueError:
            continue
        if not _allowed_v4(address):
            yield Match(IP_ADDRESS, found.start(), found.end())
    for found in IPV6_PATTERN.finditer(text):
        token = found.group().rstrip(".")
        if token.count(":") < MINIMUM_COLONS:
            continue
        try:
            version6 = ipaddress.IPv6Address(token)
        except ValueError:
            continue
        if not _allowed_v6(version6):
            yield Match(IP_ADDRESS, found.start(), found.start() + len(token))


DETECTORS: dict[str, Callable[[str], Iterator[Match]]] = {
    CREDENTIAL: _secrets,
    PRIVATE_KEY: _private_keys,
    EMAIL: _emails,
    IP_ADDRESS: _addresses,
    HOME_PATH: _home_paths,
}


def find(text: str, kinds: Sequence[str] = KINDS) -> list[Match]:
    found: list[Match] = []
    for kind in kinds:
        found.extend(DETECTORS[kind](text))
    found.sort(key=lambda match: (match.start, match.start - match.end))
    kept: list[Match] = []
    reach = 0
    for match in found:
        if match.start >= reach:
            kept.append(match)
            reach = match.end
    return kept


def redact_text(text: str, kinds: Sequence[str] = KINDS) -> tuple[str, dict[str, int]]:
    matches = find(text, kinds)
    if not matches:
        return text, {}
    counts: dict[str, int] = {}
    parts: list[str] = []
    cursor = 0
    for match in matches:
        parts.append(text[cursor : match.start])
        parts.append(PLACEHOLDER.format(kind=match.kind))
        counts[match.kind] = counts.get(match.kind, 0) + 1
        cursor = match.end
    parts.append(text[cursor:])
    return "".join(parts), counts
