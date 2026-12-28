# Feature specification

The specification `sysora.features`, version 1, says how the readings of a host become the input of a model. It exists once as a document, here, as a machine-readable list in the schema 2 manifest of a pack, and as two implementations that are tested against each other: the Rust one in the `models` crate that the agent runs, and the Python one in `ml/` that training uses. The shared tests are the golden vectors in [`ml/tests/fixtures/features/golden-v1.json`](../ml/tests/fixtures/features/golden-v1.json).

A schema 1 pack has no feature list. Its `[model.input]` is the same thing as a list of `window` features with one shared window, and the agent reads it that way, so the pack that ships with the agent keeps working unchanged.

## Feature definitions

A pack lists definitions in `[[model.input.features]]`. Each has a `kind`. A definition that sets a field its kind does not use is an error, and so is an unknown field.

| Kind | Fields | Values it produces |
| --- | --- | --- |
| `window` | `series`, `labels`, `window`, `mean`, `std` | The `window` newest values, oldest first, each normalized. |
| `delta` | `series`, `labels`, `window`, `mean`, `std` | The `window` first differences of the `window + 1` newest values, oldest first, each normalized. |
| `summary` | `series`, `labels`, `over`, `stats`, `means`, `stds` | One value per entry of `stats`, computed over the `over` newest values and normalized with the `mean` and `std` at the same position. |
| `calendar` | `periods` | A sine and a cosine for each entry of `periods`, from the wall clock of the round. Not normalized. |

A series is named exactly: the metric and the full set of labels, as in schema 1. `optional` may be set on any kind.

The statistics are `last`, `mean`, `std` (the population standard deviation), `min`, `max`, `slope` (the least-squares slope per reading) and `change` (last minus first). A summary needs `over` of at least 2. The periods are `hour` (the fraction of the UTC day) and `weekday` (the fraction of the UTC week, with 1970-01-01, a Thursday, as day 3 of a week that starts on Monday). A fraction `f` gives `sin(2πf)` and `cos(2πf)`.

## Normalization

Every normalized value is `(x - mean) / std`, clipped to `[-10, 10]`. `std` must be finite and above 0, and so must be the `mean`. The output is `f32`, computed in `f64` first.

## Layout

The input is the values of the definitions in the order listed, each definition's values together. For a window feature that is the feature-major layout of schema 1.

## Missing data

Nothing is filled in. The reading of a series is one of three states, the same ones the observers use: ready with its values, insufficient with the number it has and the number it needs, or unavailable. A reading with a value that is not finite is not ready, and neither is a `calendar` feature when no clock was supplied.

- A required feature that is not ready stops the extraction and names the feature and the state. The model observer then skips the round and counts it as insufficient or unavailable, as before.
- An `optional` feature that is not ready contributes zeros, as many as it would have produced, followed by one mask value of 0. When it is ready it contributes its values followed by a mask value of 1. Every optional feature therefore adds one value to the input, and the extraction reports which features were missing and why.

## Bounds

A definition has at most 4096 points, a specification at most 256 features and 65 536 values. A specification over a limit is rejected when the pack is opened.

## Agreement between the two implementations

The golden file holds 22 cases written by the Python generator (`sysora-ml features golden --out FILE`): every kind and statistic, clipping, constant series, calendar times including a negative one, optional features, and each missing state. The tolerance is `1e-5` absolute, and the file says so. The Rust test reads the file and the Python test checks that the generator still writes the committed bytes, so either side that changes its arithmetic fails one of the two suites. The Python tests also check hand-computed values that do not come from either implementation.

What this does not show: the features have not been used to train a model beyond the window kind, so whether a delta, summary or calendar feature helps a model is not measured.
