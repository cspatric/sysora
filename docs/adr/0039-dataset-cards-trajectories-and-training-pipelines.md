# 0039. Dataset cards, trajectory files and the training pipelines of the language model

- **Status:** Accepted
- **Date:** 2026-12-18
- **Deciders:** Project owner

## Context

The first trained models came from traces that nobody had described: where they were recorded, on what kind of host, with which faults, under what license, and what is missing from them. The language model work of the roadmap (I8) needs more: records of what an agent did, with the commands, observations, patches and test outcomes, that can be redacted, gated by the data rules of [agent-runtime.md](../agent-runtime.md), split so that the same repository or incident never sits on both sides, and then used for supervised, preference and distillation training. None of that existed, and the owner's own general model is the one that will be trained on it, so the pipelines must be correct before the first expensive run, not after ([CD-4 in the gap analysis](../gap-analysis.md)).

## Decision

1. **Data cards** ([datasets.md](../datasets.md)) are a versioned TOML format with provenance, host classes, faults, splits, known gaps and the data license, for host traces and for trajectories. `sysora-ml card validate` checks a card, scans every text of it for private data, and can cross-check it against the runs or files it describes.
2. **Trajectory files** ([lm-training.md](../lm-training.md)) are JSON Lines with a bounded reader, a redaction pass, the gates of the data rules (terms, licenses, privacy and contamination) that refuse a whole file when one record fails, and a split by repository and by incident that refuses to put one on both sides.
3. **Training entry points** for SFT, QLoRA, distillation and preference optimization read a strict configuration, build the examples and the plan, and import the heavy libraries only when a real run starts. They are unit tested with the loss functions in numpy on tiny synthetic data, without a GPU. The libraries are pinned in an optional dependency group that continuous integration does not install.
4. **Evaluation is by execution**: a patch or a diagnosis is judged by running the verifier checks of the task, and the pass rate has Wilson and paired bootstrap intervals. Text similarity is not a score. The local executor is for trusted synthetic tasks and is not a sandbox.
5. **GGUF export** is a plan with a pinned converter, a commit and the blob id of the script, checked offline, and a notice with the license obligations. Branches and short hashes are refused.

## Alternatives considered

- **Cards as free text.** Cheap, and it would not stop a card that omits its license or a path of a home directory. A validator makes the omission an error.
- **Gating by warning.** A warning is read once and then ignored. A gate that refuses the whole file is the only version that holds when a dataset is assembled from many sources.
- **Training with `trl` and `datasets`.** The pins are in the group, as asked, and the code does not use them: a plain loop with the loss written out is the part that can be tested without a GPU, and a smaller unverified surface is the safer start.
- **A sandbox for the execution harness.** The runtime work of I5 owns it. Until then the executor says what it is and the docs say it must only run tasks we wrote.

## Consequences

- **Positive:** a dataset cannot enter training without a card that passes, gates that pass and a split without leaks. The cost and the risk of the first real run are lower because the configuration, the data and the losses were exercised.
- **Negative:** nothing here trained a model. The torch code was not executed, nothing ran on a GPU, QLoRA and the real GGUF conversion were not run, and the memory estimate is a formula. A strict gate will refuse data that a looser one would let through, which is intended.
- **Follow-ups:** run the parity tests where torch is installed, make one tiny real run, and measure the memory. Replace the local executor by the sandbox of I5. Write the cards of the datasets that exist: none was written for the Lab traces in this change.
