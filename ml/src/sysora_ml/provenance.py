import re
from collections.abc import Collection
from dataclasses import dataclass

TERMS = (
    "open-weights-permissive",
    "open-weights-restricted",
    "hosted-forbids-training",
    "operator-own",
    "unknown",
)
NEVER_TRAINABLE_TERMS = frozenset({"hosted-forbids-training", "unknown"})
DEFAULT_ALLOWED_TERMS = frozenset({"open-weights-permissive", "operator-own"})
INCIDENT_SOURCES = ("lab", "real", "synthetic")
OPERATOR_OWNED = "LicenseRef-operator-owned"
PERMISSIVE_LICENSES = frozenset(
    {
        "0BSD",
        "Apache-2.0",
        "BSD-2-Clause",
        "BSD-3-Clause",
        "BSL-1.0",
        "CC0-1.0",
        "ISC",
        "MIT",
        "MIT-0",
        "PSF-2.0",
        "Unlicense",
        "Zlib",
    }
)
DOMAINS = ("memory", "cpu", "storage", "network", "kernel", "container", "agent", "other")
IDENTIFIER = re.compile(r"[A-Za-z0-9][A-Za-z0-9._\-]{0,127}")
LICENSE_TOKEN = re.compile(r"\(|\)|[^\s()]+")
LICENSE_ID = re.compile(r"(?:LicenseRef-)?[A-Za-z0-9][A-Za-z0-9.\-]*\+?")
MAXIMUM_LICENSE_LENGTH = 256
MAXIMUM_LICENSE_DEPTH = 8


class LicenseError(ValueError):
    pass


@dataclass(frozen=True)
class Expression:
    operator: str
    operands: tuple["Expression", ...] = ()
    identifier: str = ""


class _Parser:
    def __init__(self, text: str) -> None:
        if len(text) > MAXIMUM_LICENSE_LENGTH:
            raise LicenseError(
                f"a license expression is at most {MAXIMUM_LICENSE_LENGTH} characters"
            )
        self._tokens = LICENSE_TOKEN.findall(text)
        self._position = 0

    def parse(self) -> Expression:
        if not self._tokens:
            raise LicenseError("a license expression cannot be empty")
        result = self._disjunction(0)
        if self._position != len(self._tokens):
            raise LicenseError(f"unexpected {self._tokens[self._position]!r} in the license")
        return result

    def _peek(self) -> str | None:
        return self._tokens[self._position] if self._position < len(self._tokens) else None

    def _chain(self, operator: str, depth: int) -> Expression:
        parse_operand = self._conjunction if operator == "OR" else self._factor
        operands = [parse_operand(depth)]
        while self._peek() == operator:
            self._position += 1
            operands.append(parse_operand(depth))
        return operands[0] if len(operands) == 1 else Expression(operator, tuple(operands))

    def _disjunction(self, depth: int) -> Expression:
        return self._chain("OR", depth)

    def _conjunction(self, depth: int) -> Expression:
        return self._chain("AND", depth)

    def _factor(self, depth: int) -> Expression:
        piece = self._peek()
        if piece is None:
            raise LicenseError("the license expression ends too early")
        self._position += 1
        if piece == "(":
            if depth + 1 > MAXIMUM_LICENSE_DEPTH:
                raise LicenseError("the license expression nests too deeply")
            inner = self._disjunction(depth + 1)
            if self._peek() != ")":
                raise LicenseError("the license expression has an unclosed parenthesis")
            self._position += 1
            return inner
        if piece in {")", "AND", "OR", "WITH"} or not LICENSE_ID.fullmatch(piece):
            raise LicenseError(f"{piece!r} is not a license identifier")
        if self._peek() == "WITH":
            self._position += 1
            exception = self._peek()
            if exception is None or not LICENSE_ID.fullmatch(exception):
                raise LicenseError("WITH needs an exception identifier")
            self._position += 1
        return Expression("ID", identifier=piece)


def parse_license(text: str) -> Expression:
    return _Parser(text.strip()).parse()


def is_license_like(text: str) -> bool:
    try:
        parse_license(text)
    except LicenseError:
        return False
    return True


def _allows(expression: Expression, allowed: Collection[str], operator_owned: bool) -> bool:
    if expression.operator == "ID":
        identifier = expression.identifier.removesuffix("+")
        return identifier in allowed or (operator_owned and identifier == OPERATOR_OWNED)
    results = (_allows(operand, allowed, operator_owned) for operand in expression.operands)
    return any(results) if expression.operator == "OR" else all(results)


def is_permissive(
    text: str,
    allowed: Collection[str] = PERMISSIVE_LICENSES,
    *,
    operator_owned: bool = True,
) -> bool:
    try:
        expression = parse_license(text)
    except LicenseError:
        return False
    return _allows(expression, allowed, operator_owned)
