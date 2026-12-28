import datetime
import math
import re
from collections.abc import Callable, Mapping, Sequence
from typing import Any

DEFAULT_TEXT_LIMIT = 4_096
DEFAULT_ITEM_LIMIT = 100_000
ISO_DATE = re.compile(r"\d{4}-\d{2}-\d{2}")
PLAIN_KEY = re.compile(r"[A-Za-z0-9_.\-]{1,64}")
COUNT_KIND = re.compile(r"[a-z][a-z0-9\-]{0,31}")
MISSING = object()


class Problems:
    def __init__(self) -> None:
        self.items: list[str] = []

    def add(self, message: str) -> None:
        self.items.append(message)

    def __len__(self) -> int:
        return len(self.items)

    def raise_if_any(self, error: Callable[[str], Exception]) -> None:
        if self.items:
            raise error("; ".join(self.items))


class Section:
    def __init__(
        self, raw: object, path: str, problems: Problems, *, null_is_missing: bool = False
    ) -> None:
        self.path = path
        self.problems = problems
        self._null_is_missing = null_is_missing
        self._seen: set[str] = set()
        self._children: list[Section] = []
        if isinstance(raw, Mapping):
            self._raw: Mapping[str, Any] = raw
        else:
            problems.add(f"{path or 'the document'} must be a table")
            self._raw = {}

    def name(self, key: str) -> str:
        return f"{self.path}.{key}" if self.path else key

    def has(self, key: str) -> bool:
        return key in self._raw

    def raw(self, key: str) -> object:
        value = self._fetch(key, True)
        return None if value is MISSING else value

    def names(self) -> list[str]:
        self._seen.update(self._raw)
        return list(self._raw)

    def _fetch(self, key: str, required: bool) -> object:
        self._seen.add(key)
        if key in self._raw and not (self._null_is_missing and self._raw[key] is None):
            return self._raw[key]
        if required:
            self.problems.add(f"{self.name(key)} is required")
        return MISSING

    def _text(self, key: str, value: object, limit: int, allow_empty: bool) -> str | None:
        if not isinstance(value, str):
            self.problems.add(f"{self.name(key)} must be a string")
            return None
        if not allow_empty and not value.strip():
            self.problems.add(f"{self.name(key)} must not be empty")
            return None
        if len(value) > limit:
            self.problems.add(f"{self.name(key)} is longer than {limit} characters")
            return None
        return value

    def text(self, key: str, *, limit: int = DEFAULT_TEXT_LIMIT, allow_empty: bool = False) -> str:
        found = self._text(key, self._fetch(key, True), limit, allow_empty)
        return "" if found is None else found

    def optional_text(
        self, key: str, *, limit: int = DEFAULT_TEXT_LIMIT, allow_empty: bool = False
    ) -> str | None:
        value = self._fetch(key, False)
        return None if value is MISSING else self._text(key, value, limit, allow_empty)

    def pattern(self, key: str, expression: re.Pattern[str], expected: str) -> str:
        found = self.text(key)
        if found and not expression.fullmatch(found):
            self.problems.add(f"{self.name(key)} must be {expected}")
            return ""
        return found

    def optional_pattern(self, key: str, expression: re.Pattern[str], expected: str) -> str | None:
        found = self.optional_text(key)
        if found is not None and not expression.fullmatch(found):
            self.problems.add(f"{self.name(key)} must be {expected}")
            return None
        return found

    def choice(self, key: str, allowed: Sequence[str]) -> str:
        found = self.text(key)
        if found and found not in allowed:
            self.problems.add(f"{self.name(key)} must be one of {', '.join(allowed)}")
            return ""
        return found

    def optional_choice(self, key: str, allowed: Sequence[str]) -> str | None:
        found = self.optional_text(key)
        if found is not None and found not in allowed:
            self.problems.add(f"{self.name(key)} must be one of {', '.join(allowed)}")
            return None
        return found

    def _integer(self, key: str, value: object, minimum: int, maximum: int | None) -> int | None:
        if not isinstance(value, int) or isinstance(value, bool):
            self.problems.add(f"{self.name(key)} must be an integer")
            return None
        if value < minimum or (maximum is not None and value > maximum):
            bound = f"at least {minimum}" if maximum is None else f"from {minimum} to {maximum}"
            self.problems.add(f"{self.name(key)} must be {bound}")
            return None
        return value

    def integer(self, key: str, *, minimum: int = 0, maximum: int | None = None) -> int:
        found = self._integer(key, self._fetch(key, True), minimum, maximum)
        return minimum if found is None else found

    def optional_integer(
        self, key: str, *, minimum: int = 0, maximum: int | None = None
    ) -> int | None:
        value = self._fetch(key, False)
        return None if value is MISSING else self._integer(key, value, minimum, maximum)

    def _number(
        self,
        key: str,
        value: object,
        minimum: float | None,
        maximum: float | None,
        exclusive: bool,
    ) -> float | None:
        if (
            isinstance(value, bool)
            or not isinstance(value, int | float)
            or not math.isfinite(value)
        ):
            self.problems.add(f"{self.name(key)} must be a finite number")
            return None
        number = float(value)
        too_low = minimum is not None and (number <= minimum if exclusive else number < minimum)
        if too_low or (maximum is not None and number > maximum):
            low = "" if minimum is None else f"{'above' if exclusive else 'at least'} {minimum}"
            high = "" if maximum is None else f"at most {maximum}"
            self.problems.add(
                f"{self.name(key)} must be {' and '.join(p for p in (low, high) if p)}"
            )
            return None
        return number

    def number(
        self,
        key: str,
        *,
        minimum: float | None = None,
        maximum: float | None = None,
        exclusive: bool = False,
    ) -> float:
        found = self._number(key, self._fetch(key, True), minimum, maximum, exclusive)
        return 0.0 if found is None else found

    def optional_number(
        self,
        key: str,
        *,
        minimum: float | None = None,
        maximum: float | None = None,
        exclusive: bool = False,
    ) -> float | None:
        value = self._fetch(key, False)
        if value is MISSING:
            return None
        return self._number(key, value, minimum, maximum, exclusive)

    def flag(self, key: str) -> bool:
        value = self._fetch(key, True)
        if value is MISSING:
            return False
        if not isinstance(value, bool):
            self.problems.add(f"{self.name(key)} must be true or false")
            return False
        return value

    def nullable_flag(self, key: str) -> bool | None:
        value = self._fetch(key, False)
        if value is MISSING:
            return None
        if not isinstance(value, bool):
            self.problems.add(f"{self.name(key)} must be true or false")
            return None
        return value

    def optional_flag(self, key: str, default: bool) -> bool:
        value = self._fetch(key, False)
        if value is MISSING:
            return default
        if not isinstance(value, bool):
            self.problems.add(f"{self.name(key)} must be true or false")
            return default
        return value

    def _strings(
        self, key: str, value: object, items: int, length: int, unique: bool, allow_empty: bool
    ) -> tuple[str, ...] | None:
        if not isinstance(value, list):
            self.problems.add(f"{self.name(key)} must be a list of strings")
            return None
        if len(value) > items:
            self.problems.add(f"{self.name(key)} has more than {items} items")
            return None
        found: list[str] = []
        for index, item in enumerate(value):
            text = self._text(f"{key}[{index}]", item, length, allow_empty=False)
            if text is None:
                return None
            found.append(text)
        if unique and len(set(found)) != len(found):
            self.problems.add(f"{self.name(key)} must not repeat an item")
            return None
        if not allow_empty and not found:
            self.problems.add(f"{self.name(key)} must not be empty")
            return None
        return tuple(found)

    def strings(
        self,
        key: str,
        *,
        items: int = DEFAULT_ITEM_LIMIT,
        length: int = DEFAULT_TEXT_LIMIT,
        unique: bool = False,
        allow_empty: bool = True,
    ) -> tuple[str, ...]:
        found = self._strings(key, self._fetch(key, True), items, length, unique, allow_empty)
        return () if found is None else found

    def optional_strings(
        self,
        key: str,
        *,
        items: int = DEFAULT_ITEM_LIMIT,
        length: int = DEFAULT_TEXT_LIMIT,
        unique: bool = False,
        allow_empty: bool = True,
    ) -> tuple[str, ...] | None:
        value = self._fetch(key, False)
        if value is MISSING:
            return None
        return self._strings(key, value, items, length, unique, allow_empty)

    def _date(self, key: str, value: object) -> datetime.date | None:
        if isinstance(value, datetime.datetime):
            return value.date()
        if isinstance(value, datetime.date):
            return value
        if isinstance(value, str) and ISO_DATE.fullmatch(value):
            try:
                return datetime.date.fromisoformat(value)
            except ValueError:
                pass
        self.problems.add(f"{self.name(key)} must be an ISO date such as 2026-12-18")
        return None

    def date(self, key: str) -> datetime.date | None:
        value = self._fetch(key, True)
        return None if value is MISSING else self._date(key, value)

    def optional_date(self, key: str) -> datetime.date | None:
        value = self._fetch(key, False)
        return None if value is MISSING else self._date(key, value)

    def counts(
        self, key: str, allowed: Sequence[str] | None, *, optional: bool = False
    ) -> dict[str, int]:
        value = self._fetch(key, not optional)
        if value is MISSING:
            return {}
        table = self.table_of(key, value)
        found: dict[str, int] = {}
        for name in table.names():
            if allowed is not None and name not in allowed:
                self.problems.add(f"{table.path}.{name} is not one of {', '.join(allowed)}")
            elif allowed is None and not COUNT_KIND.fullmatch(name):
                self.problems.add(f"{table.path} has a name that is not a plain kind")
            else:
                found[name] = table.integer(name)
        return found

    def table_of(self, key: str, value: object) -> "Section":
        child = Section(value, self.name(key), self.problems, null_is_missing=self._null_is_missing)
        self._children.append(child)
        return child

    def table(self, key: str) -> "Section":
        value = self._fetch(key, True)
        return self.table_of(key, {} if value is MISSING else value)

    def optional_table(self, key: str) -> "Section | None":
        value = self._fetch(key, False)
        return None if value is MISSING else self.table_of(key, value)

    def tables(
        self, key: str, *, items: int = DEFAULT_ITEM_LIMIT, required: bool = True
    ) -> list["Section"]:
        value = self._fetch(key, required)
        if value is MISSING:
            return []
        if not isinstance(value, list):
            self.problems.add(f"{self.name(key)} must be a list of tables")
            return []
        if len(value) > items:
            self.problems.add(f"{self.name(key)} has more than {items} entries")
            return []
        return [self.table_of(f"{key}[{index}]", item) for index, item in enumerate(value)]

    def finish(self) -> None:
        for key in self._raw:
            if key not in self._seen:
                shown = key if PLAIN_KEY.fullmatch(key) else "<key>"
                self.problems.add(f"{self.name(shown)} is not a known key")
        for child in self._children:
            child.finish()
