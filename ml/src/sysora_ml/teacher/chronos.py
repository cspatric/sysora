from collections.abc import Sequence
from typing import Any

from .scores import QUANTILES, TeacherError

DEFAULT_MODEL = "amazon/chronos-bolt-tiny"
DEFAULT_REVISION = "a0e552de83495b5c28c14c71c374f3e33280b340"
MISSING = (
    "the teacher needs torch and chronos-forecasting: "
    "install them with  uv sync --extra teacher  in the ml directory of the repository"
)


class ChronosForecaster:
    def __init__(self, model: str = DEFAULT_MODEL, revision: str = DEFAULT_REVISION) -> None:
        try:
            import torch
            from chronos import BaseChronosPipeline
        except ModuleNotFoundError as error:
            raise TeacherError(MISSING) from error
        self._torch: Any = torch
        self._pipeline: Any = BaseChronosPipeline.from_pretrained(
            model, revision=revision, device_map="cpu", dtype=torch.float32
        )
        self.model = model
        self.revision = revision

    def forecast(self, contexts: Sequence[Sequence[float]]) -> list[tuple[float, float, float]]:
        if not contexts:
            return []
        tensors = [
            self._torch.tensor(list(context), dtype=self._torch.float32) for context in contexts
        ]
        with self._torch.no_grad():
            quantiles, _ = self._pipeline.predict_quantiles(
                tensors, prediction_length=1, quantile_levels=list(QUANTILES)
            )
        rows = quantiles[:, 0, :].tolist()
        return [(float(row[0]), float(row[1]), float(row[2])) for row in rows]
