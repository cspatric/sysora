import json
import re
from collections.abc import Callable
from dataclasses import dataclass
from typing import Protocol

from ..trajectories.record import (
    Approval,
    ErrorEvent,
    Event,
    Message,
    Observation,
    ToolCall,
    Trajectory,
)

TEMPLATES = ("chatml", "plain")
COUNTERS = ("bytes", "words", "chars4")
ASSISTANT = "assistant"
TOOL = "tool"
WORD = re.compile(r"\w+|[^\w\s]")
CHARACTERS_PER_TOKEN = 4
BYTE_VOCABULARY = 257
BYTE_PAD = 256


class TemplateError(ValueError):
    pass


@dataclass(frozen=True)
class Segment:
    text: str
    train: bool


@dataclass(frozen=True)
class Turn:
    role: str
    text: str


class Tokenizer(Protocol):
    def encode(self, text: str) -> list[int]: ...


class ChatTemplate(Protocol):
    @property
    def name(self) -> str: ...

    def render(self, turn: Turn) -> tuple[Segment, ...]: ...


class ByteTokenizer:
    vocab_size = BYTE_VOCABULARY
    pad_id = BYTE_PAD

    def encode(self, text: str) -> list[int]:
        return list(text.encode("utf-8"))


class CountingTokenizer:
    def __init__(self, counter: Callable[[str], int]) -> None:
        self._counter = counter

    def encode(self, text: str) -> list[int]:
        return [0] * self._counter(text)


def count_bytes(text: str) -> int:
    return len(text.encode("utf-8"))


def count_words(text: str) -> int:
    return len(WORD.findall(text))


def count_quarter_characters(text: str) -> int:
    return -(-len(text) // CHARACTERS_PER_TOKEN)


def counter_for(name: str) -> Callable[[str], int]:
    counters = {
        "bytes": count_bytes,
        "words": count_words,
        "chars4": count_quarter_characters,
    }
    if name not in counters:
        raise TemplateError(f"the token counter must be one of {', '.join(COUNTERS)}")
    return counters[name]


@dataclass(frozen=True)
class ChatMl:
    name: str = "chatml"

    def render(self, turn: Turn) -> tuple[Segment, ...]:
        if turn.role == ASSISTANT:
            return (
                Segment("<|im_start|>assistant\n", False),
                Segment(f"{turn.text}<|im_end|>\n", True),
            )
        return (Segment(f"<|im_start|>{turn.role}\n{turn.text}<|im_end|>\n", False),)


@dataclass(frozen=True)
class Plain:
    name: str = "plain"

    def render(self, turn: Turn) -> tuple[Segment, ...]:
        header = f"### {turn.role.capitalize()}\n"
        if turn.role == ASSISTANT:
            return Segment(header, False), Segment(f"{turn.text}\n\n", True)
        return (Segment(f"{header}{turn.text}\n\n", False),)


def template_for(name: str) -> ChatTemplate:
    if name == "chatml":
        return ChatMl()
    if name == "plain":
        return Plain()
    raise TemplateError(f"the template must be one of {', '.join(TEMPLATES)}")


def _call_text(call: ToolCall) -> str:
    document = {"tool_call": {"id": call.id, "name": call.name, "arguments": call.arguments}}
    return json.dumps(document, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def _observation_text(observation: Observation) -> str:
    if observation.truncated:
        return f"{observation.excerpt}\n[truncated, {observation.size} bytes in total]"
    return observation.excerpt


def _turn(event: Event) -> Turn:
    if isinstance(event, Message):
        return Turn(event.role, event.content)
    if isinstance(event, ToolCall):
        return Turn(ASSISTANT, _call_text(event))
    if isinstance(event, Observation):
        return Turn(TOOL, _observation_text(event))
    if isinstance(event, Approval):
        return Turn(TOOL, f"approval {event.decision} by {event.actor} for {event.call_id}")
    if isinstance(event, ErrorEvent):
        return Turn(TOOL, f"error {event.kind}: {event.message}")
    raise TemplateError("an event of an unknown type cannot be rendered")


def conversation(record: Trajectory) -> tuple[Turn, ...]:
    turns = [_turn(event) for event in record.events]
    answer = record.outputs.final_answer
    if answer and not any(
        turn.role == ASSISTANT and turn.text.strip() == answer.strip() for turn in turns
    ):
        turns.append(Turn(ASSISTANT, answer))
    return tuple(turns)


def segments(record: Trajectory, template: ChatTemplate) -> tuple[Segment, ...]:
    found: list[Segment] = []
    for turn in conversation(record):
        found.extend(template.render(turn))
    return tuple(found)
