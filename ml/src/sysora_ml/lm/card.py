from ..cards.model import TrajectoryCard
from ..cards.parse import parse_document, read_document
from .config import LmConfig
from .examples import DataError


def check_card(config: LmConfig) -> None:
    path = config.data.card
    card, problems = parse_document(read_document(path))
    if card is None or problems:
        first = problems[0] if problems else "the card could not be read"
        raise DataError(
            f"the data card {path} has {len(problems)} problems, the first is: {first}; "
            "run sysora-ml card validate"
        )
    if not isinstance(card, TrajectoryCard):
        raise DataError(f"the data card {path} must have the kind trajectories")
    if card.purpose != config.purpose:
        raise DataError(
            f"the data card {path} is for {card.purpose}, and the method {config.method} "
            f"needs {config.purpose}"
        )
