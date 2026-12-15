import re

from .windows import FeatureKey

METRIC = re.compile(r"^[A-Za-z_][A-Za-z0-9_.:-]*$")
LABEL_NAME = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*$")
DURATION = re.compile(r"^(\d+(?:\.\d+)?)(ms|s|m|h)$")
UNITS_MS = {"ms": 1.0, "s": 1_000.0, "m": 60_000.0, "h": 3_600_000.0}


class SpecError(ValueError):
    pass


def parse_duration(text: str) -> int:
    match = DURATION.match(text.strip())
    if match is None:
        raise SpecError(f"{text!r} is not a duration such as 500ms, 30s, 5m or 2h")
    milliseconds = round(float(match.group(1)) * UNITS_MS[match.group(2)])
    if milliseconds < 1:
        raise SpecError(f"{text!r} is shorter than one millisecond")
    return milliseconds


def _quoted(text: str, start: int) -> tuple[str, int]:
    characters: list[str] = []
    index = start + 1
    while index < len(text):
        character = text[index]
        if character == "\\" and index + 1 < len(text):
            characters.append(text[index + 1])
            index += 2
            continue
        if character == '"':
            return "".join(characters), index + 1
        characters.append(character)
        index += 1
    raise SpecError("a label value is missing its closing quote")


def parse_feature(text: str) -> FeatureKey:
    body = text.strip()
    brace = body.find("{")
    name = body if brace < 0 else body[:brace]
    if METRIC.match(name) is None:
        raise SpecError(f"{name!r} is not a metric name")
    if brace < 0:
        return FeatureKey.of(name)
    if not body.endswith("}"):
        raise SpecError("the labels must end with a closing brace")
    labels: dict[str, str] = {}
    inner = body[brace + 1 : -1]
    index = 0
    while index < len(inner):
        equals = inner.find("=", index)
        if equals < 0:
            raise SpecError("a label needs a name, an equals sign and a quoted value")
        key = inner[index:equals].strip()
        if LABEL_NAME.match(key) is None:
            raise SpecError(f"{key!r} is not a label name")
        if key in labels:
            raise SpecError(f"the label {key!r} is given twice")
        cursor = equals + 1
        while cursor < len(inner) and inner[cursor] == " ":
            cursor += 1
        if cursor >= len(inner) or inner[cursor] != '"':
            raise SpecError(f"the value of the label {key!r} must be in double quotes")
        value, index = _quoted(inner, cursor)
        labels[key] = value
        while index < len(inner) and inner[index] == " ":
            index += 1
        if index < len(inner):
            if inner[index] != ",":
                raise SpecError("labels are separated by commas")
            index += 1
    return FeatureKey.of(name, labels)
