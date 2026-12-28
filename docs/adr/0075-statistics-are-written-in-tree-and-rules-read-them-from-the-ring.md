# 0075. The statistics are written in the event engine, and rules read the quantile from the retained points

- **Status:** Accepted
- **Date:** 2026-12-23
- **Deciders:** Project owner

## Context

The observability documentation listed histograms, quantiles and moving averages as not built. Two uses were waiting: threshold rules that compare a moving average or a high quantile of a metric over a window, and the per-host calibration of [ADR 0073](0073-per-host-calibration-of-model-alerts-is-opt-in.md), which needs the quantile of a score over a day without keeping the day's scores. The project keeps its runtime dependencies few and its memory bounded.

## Decision

We will write two primitives in `sysora-event-engine`: `Ewma`, a time-weighted average defined by a half-life in seconds, and `QuantileSketch`, a log-bucket sketch with a relative error between 0.001 and 0.1 (0.01 by default), a bucket count that is capped at 4,096, exact count, minimum and maximum, and a merge that equals the sketch of the concatenation. Both refuse non-finite values, and their serialized form is validated on reading, so a corrupt state file cannot build an unbounded or inconsistent value. Neither adds a dependency.

We will add the `ewma` and `quantile` signals to threshold rules, with the keys `half_life`, `quantile` and `window`. The rule reads the points the series already retains in its ring and computes the exact quantile of the window, with the rank `floor(q * (n - 1))`, so a rule needs no sketch. A rule skips the round while the history does not cover the window or holds too few points for the quantile. The new fields are not written when unset, so the output of every existing rule is unchanged, and the keys are checked as strictly as the others.

## Alternatives considered

- **A crate for the sketch or the average.** It adds a dependency to a crate that does not have one for this, and none was checked for the bound on buckets and the validated decoding that the state file needs.
- **A sketch for the rule signals too.** The ring already holds the points, and the exact quantile of a window is cheaper to reason about than an estimate. The sketch is reserved for what must outlive the ring.
- **A t-digest.** Its error is not bounded relative to the value, and its merge does not equal the sketch of the concatenation.

## Consequences

- **Positive:** a bounded structure for a long window, measured by capacity at 2,128, 65,616 and 131,152 bytes for 64, 2,048 and 4,096 buckets, against bounds of 2,160, 65,648 and 131,184 (an allocator was not instrumented, since the workspace forbids `unsafe`). Tests compare the sketch with exact quantiles where its guarantee holds.
- **Negative:** the guarantee depends on the buckets not collapsing; with a very small relative error and a very wide range the low quantiles lose it, and `guaranteed(q)` says when. The window of a rule is limited by the ring.
- **Follow-ups:** histograms of metric values are still not built.
