# 0037. A versioned feature specification, pack schema 2 and shadow mode

- **Status:** Accepted
- **Date:** 2026-12-18
- **Deciders:** Project owner

## Context

The model observer read one thing: the `window` newest values of each series, normalized. That is the input of the three shipped Nano models, and it is fixed in code on the agent side and in the trainer on the Python side, which agree only because two tests say so. A model that reads a difference, a summary or the time of day, or that is trained by someone else, needs the input defined once and checked on both sides. A pack also could not name several outputs, say how a raw output becomes a score, or run without raising alerts, so a model could not be judged on a real host before it was trusted ([IN-1, IN-2 and IN-5 in the gap analysis](../gap-analysis.md)).

The constraints are the ones of [ADR 0007](0007-models-and-detectors-as-observers.md) and [ADR 0021](0021-model-pack-next-to-the-binary.md): the pack that ships must keep loading unchanged, a model that cannot be used is rejected alone, nothing is guessed from missing data, and Python and Rust meet only through versioned files.

## Decision

1. **One specification, `sysora.features` version 1**, in [features.md](../features.md): the kinds `window`, `delta`, `summary` and `calendar`, the normalization, the layout, bounds, and the explicit states for missing data. It is implemented once in Rust (`models::features`) and once in Python (`sysora_ml.features`). A golden file written by the Python generator is checked by both suites with a stated tolerance of `1e-5`, and a Python test fails when the generator no longer writes the committed bytes. The agent's model observer uses the Rust extraction for every model, schema 1 included, which is a `window` feature list.
2. **Pack schema 2** next to schema 1, in the same build. A schema 2 manifest is strict, names the specification by id and version, lists features and named outputs, and carries a model `version`, a `card`, a `precision` and a `mode`. Each output has optional thresholds and a calibration: identity, logistic, or a percentile table that `sysora-ml` fits from the scores of a host. A schema 1 pack is read as before and gets an active mode, no named outputs and its window as the feature list. A build that knows only schema 1 refuses a schema 2 pack whole, by its number.
3. **Shadow mode** is a per-model `mode` in the pack. A shadow model runs and publishes `model.score` with a `mode="shadow"` label, and its findings leave the observer under the name `model-shadow`; the agent writes them as `shadow` records, outside incidents and finding counts. `sysora-ml compare --shadow` scores the records as they ran against the same records with shadow findings counted, on the same runs, with the paired intervals of [evaluation](../evaluation.md). Promotion is a new pack with `mode = "active"`.

## Alternatives considered

- **A flag on the finding record.** A reader that does not know the flag would count a shadow finding as an alert. A separate record kind makes an old reader fail on the line, which is the safer error. The cost is one more record kind to document and match.
- **A setting that overrides the mode of a model in the agent configuration.** It avoids a new pack to promote, and every construction of the configuration in the workspace would change. It was not built; a pack carries its own mode.
- **Extending schema 1 with the new keys.** Schema 1 readers ignore unknown keys, so an old agent would load a GRU pack as a perceptron with the wrong input and reject it for a confusing reason, or, worse, read a calibrated output as a raw score. A new number refuses it cleanly.
- **A separate crate for the features** (`sysora-features`, proposed in [modules.md](../modules.md)). The extraction depends on nothing but the manifest types, so it lives in `sysora-models` and can move when a second consumer needs it.
- **Recording every shadow score in a record.** The recorded trace already replays to the same scores, and a record per round per model would multiply the volume of the records files. The `shadow` records say when the model would have alerted, which is what the comparison needs.

## Consequences

- **Positive:** a model can read more than a window, and the input is defined once and tested across languages. A new model can be run beside the statistical observers before it is allowed to alert, and judged by the same intervals as everything else. The shipped pack is untouched and a test loads it from this build.
- **Negative:** two record kinds now carry findings, so a consumer that wants every finding must match both, and the agent's `Record` enum grew a variant that every exhaustive match had to handle. A schema 2 manifest rejects unknown keys, so a newer pack does not open on an older schema 2 reader. The projection of a schema 2 input onto the schema 1 `InputSpec` that `sysora models` still holds is for display only.
- **Follow-ups:** measure whether delta, summary and calendar features help a model, which nothing here shows. Decide whether an operator override of the mode is worth its configuration change. Teach the model card to be read by `sysora models`, which only names the file today.
