import importlib.util
import unittest

import numpy as np

from sysora_ml.lm import losses

TORCH = importlib.util.find_spec("torch") is not None


@unittest.skipUnless(TORCH, "torch is not installed")
class Parity(unittest.TestCase):
    def setUp(self) -> None:
        import torch

        from sysora_ml.lm import torch_losses

        self.torch = torch
        self.tl = torch_losses
        generator = np.random.default_rng(5)
        self.student = generator.normal(size=(3, 6, 9))
        self.teacher = generator.normal(size=(3, 6, 9))
        self.labels = generator.integers(0, 9, size=(3, 6))
        self.mask = generator.integers(0, 2, size=(3, 6))
        self.mask[:, 0] = 1

    def tensor(self, array: np.ndarray) -> object:
        return self.torch.tensor(array)

    def test_cross_entropy_matches_the_reference(self) -> None:
        for normalization in ("token", "sequence"):
            expected = losses.masked_cross_entropy(
                self.student, self.labels, self.mask, normalization
            )
            found = self.tl.masked_cross_entropy(
                self.tensor(self.student),
                self.tensor(self.labels),
                self.tensor(self.mask),
                normalization,
            )
            self.assertAlmostEqual(float(found), expected, places=9)

    def test_distillation_matches_the_reference(self) -> None:
        expected = losses.distillation_loss(
            self.student, self.teacher, self.labels, self.mask, temperature=2.0, alpha=0.4
        )
        found = self.tl.distillation_loss(
            self.tensor(self.student),
            self.tensor(self.teacher),
            self.tensor(self.labels),
            self.tensor(self.mask),
            temperature=2.0,
            alpha=0.4,
        )
        self.assertAlmostEqual(float(found[0]), expected.loss, places=9)

    def test_preference_losses_match_the_reference(self) -> None:
        values = [np.array([-10.0, -8.0]), np.array([-12.0, -7.0])]
        values += [np.array([-11.0, -8.0]), np.array([-11.0, -8.0])]
        for variant in ("sigmoid", "ipo"):
            expected = losses.preference_loss(*values, beta=0.1, variant=variant)
            found = self.tl.preference_loss(
                *[self.tensor(item) for item in values], beta=0.1, variant=variant
            )
            self.assertAlmostEqual(float(found[0]), expected.loss, places=9)
            self.assertAlmostEqual(float(found[1]), expected.reward_margin, places=9)
            self.assertAlmostEqual(float(found[2]), expected.accuracy, places=9)


if __name__ == "__main__":
    unittest.main()
