# 0073. Per-host calibration of model alerts is opt-in and the pack calibration stays the default

- **Status:** Accepted
- **Date:** 2026-12-23
- **Deciders:** Project owner

## Context

A model of the pack scores a window of features between 0 and 1, and the pack declares the thresholds above which the score raises a finding. The thresholds were chosen on the training data, so they say nothing about how a particular host behaves. On a recording of a real server that ran the `0.1.0-alpha.3` agent for 50 hours, with no OOM kill, a model had a finding open for 28.1% of the run, and 36.8% of it after the first 12 hours. The recording has no labels, so it cannot say whether those findings were true.

A limit learned from the host's own scores could cut such findings, and it could also hide a real fault. Two recordings of one server were available to measure it (see [evaluation](../evaluation.md#replaying-recordings-with-host-calibration)).

## Decision

We will add `models.calibration`, with `"pack"` as the default and `"host"` as an opt-in. In `pack` mode nothing changes: no state file is written, the status has no `calibration` section and the records are the same, byte for byte, as before the feature. In `host` mode each output of each model learns a limit during `models.warmup`, and a finding is raised only when the score is above the learned limit, multiplied by `models.host_margin`, and at or above the threshold of the pack. The host limit can only make a model quieter, never more sensitive than the pack. If the limit comes to 1 or more, the output cannot alert, and the status says so. During the warm-up findings are held back and counted.

Alongside it we will add `models.raise_after`, `models.clear_after` and `models.cooldown`, which apply to every mode. The first two keep the values that were fixed in code (2 and 3), and the cooldown, off by default, suppresses a new finding of an output for a time after it cleared.

The learned state is kept in `models.state`, keyed by the digest of the model file and the output name, and is ignored and counted when the digest or the settings differ. The replay never reads or writes it.

## Alternatives considered

- **Make host calibration the default.** The recordings show no benefit and one loss, so a default that changes what every installation reports is not justified.
- **Tune the thresholds of the pack on the host's own data.** It needs labels or a model of what is normal, and the pack is verified by digest; a host limit on top of the pack leaves the pack untouched.
- **Learn without persisting.** Every restart would start a new warm-up and hold findings back for up to the length of the warm-up, which is 24 hours by default.
- **Calibrate on the model's input features instead of its score.** It would need a baseline per feature and would not follow what the model actually decides on.

## Consequences

- **Positive:** an operator who finds a model too noisy on a host has a bounded, inspectable, reversible option. It is visible in `sysora status` and `sysora doctor`, and nothing changes for anyone who does not turn it on.
- **Negative:** the measurement did not show a benefit. On the quiet recording the limit removed nothing, and on the recording with an OOM kill every ten minutes the setting at quantile 0.99 muted the model and the findings that overlapped OOM rounds. The defaults of the host settings were not tuned, because no setting that helps was found. A host that is warming up is blind for the length of the warm-up.
- **Follow-ups:** repeat the measurement on hosts with labelled incidents before recommending any value; decide whether a refreshed baseline is worth building ([ADR 0074](0074-an-incident-in-the-warm-up-is-not-learned-and-the-baseline-is-frozen.md)); a `models.state` default of `/var/lib/sysora/model-state.json` is not writable by an agent run by a regular user, so the operator sets the path (Verify).
