# 0074. An incident in the warm-up is kept out of the baseline by taking a minimum, and the baseline is frozen

- **Status:** Accepted
- **Date:** 2026-12-23
- **Deciders:** Project owner

## Context

A baseline learned from a host's own scores during a warm-up learns whatever happened in it. If a fault is under way while the host warms up, a limit learned from the warm-up treats the fault as normal and hides it afterwards. This is the contamination problem of any learned baseline, and the measurement showed it: on a recording of a server with an OOM kill about every ten minutes, every quarter of a warm-up held the incident and the learned limit was 0.997 at quantile 0.99, where the score of the incident already is.

A second question is whether the baseline stays as it was learned (frozen) or keeps being updated (refreshed). A refreshed baseline follows a change of regime, and it also follows a slow fault and learns it.

## Decision

We will split the warm-up into four equal quarters, keep a bounded quantile sketch of the score for each, and learn as the limit the lowest of the quantiles of the quarters that have enough data, at least 5 readings and enough for the quantile to be guaranteed. A quarter that holds a short incident has a high quantile and the minimum ignores it. At least two valid quarters are needed, or one when the progress is already twice the warm-up. Only time between scored rounds counts as progress, and a gap of more than 6 intervals, or 60 seconds if longer, counts as that much and no more. The learned value is taken with the sketch's relative error added and capped at the largest score of its quarter, and a finding needs a score strictly above it.

We will freeze the baseline once it is learned and drop the sketches. The state kept is the learned value and the chunks that produced it. A new baseline needs a new warm-up, started by removing the entry or changing the settings that are part of the key.

The warm-up must last at least 40 intervals and 1 minute, and at most 30 days, the quantile must be in (0.5, 1) and the margin in 1 to 10, so that a quarter can hold enough rounds.

## Alternatives considered

- **Pool all rounds in one sketch.** It is the simplest, and one incident of any length in the warm-up raises the quantile. The minimum over quarters was preferred on reasoning, and the two were not compared on a recording, so the choice is not measured.
- **A refreshed baseline.** On the quiet recording the score regime changed after the first day. Counted offline on the scores, a rolling baseline had 21% and 33% fewer rounds at or above the pack's warning than the frozen one for `nano-cpu` after 12 hours, at quantiles 0.9 and 0.99, and the frozen one had none fewer. It would also learn a slow fault as normal, and that cost was not measured, since neither recording has one. It is not built as product behavior.
- **Detect the incident and exclude its rounds.** It needs a notion of incident that the warm-up does not have, since the findings are held back during it.
- **A median or a robust scale over the score.** The score of a model is bounded and often near 0 with a heavy tail, so the quantile of the tail is the quantity that matters.

## Consequences

- **Positive:** a short incident in the warm-up does not raise the limit. This is tested on synthetic scores, and no recording has such an incident to test it on. The memory is bounded: a sketch of at most 512 buckets for each quarter and output, and nothing grows after the warm-up.
- **Negative:** a chronic incident is learned as normal, because it is in every quarter, and the measured effect was to mute the model and its overlap with OOM rounds. A frozen baseline does not follow a regime change, and on the quiet recording a baseline from the first day gave no reduction at all after 12 hours.
- **Follow-ups:** measure the pooled sketch against the minimum on a recording with a labelled incident in the warm-up; decide on a refreshed baseline with a limit on how fast it may rise, and a command to start a new warm-up (`sysora models relearn` is not built).
