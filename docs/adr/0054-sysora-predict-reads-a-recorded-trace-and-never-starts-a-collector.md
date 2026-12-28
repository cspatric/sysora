# 0054. `sysora predict` reads a recorded trace and never starts a collector

- **Status:** Accepted
- **Date:** 2026-12-22
- **Deciders:** Project owner

## Context

The agent forecasts inside its own process, and the finding that results says a time. An operator has two questions that the finding does not answer: what the same forecast says now, with a different horizon or limit, and why a series has no forecast. The recorder already writes every sample to a trace that `replay` and `trace` read, and the status file already holds the capability registry that says why a collector gave nothing.

## Decision

We will add `sysora predict`, which reads a trace of the recorder, a directory that holds `trace.jsonl`, or the rotated files of either, from the oldest to the newest, and optionally the records of a file sink. It feeds the samples into a bounded store, takes the last timestamp of the trace as the present so that a run is repeatable, and runs the core of [0052](0052-one-forecasting-core-serves-the-detectors-and-predict.md) on the tiered history of [0053](0053-forecasts-read-the-retention-tiers-after-the-raw-ring-drops-a-point.md) for every selected series. The default selection is the series that can run out, with the built-in limits of the shipped rules. `--series` takes names with `*`, `--mount` keeps the series of those mounts, `--limit` replaces the limit of one metric and accepts a unit, `--horizon` and `--lookback` are bounded, and `--json` prints the same report as the table. A series that matches nothing is reported as `series_missing` with the reason that the status file gives for the collector or the signal, or says that the trace holds no samples. The exit code is 0, 1 for an error, 2 for a usage error and 3 when at least one series is forecast to reach its limit with its median inside the horizon. The command never starts a collector, never writes a file, reads at most 1 GiB of trace and 256 series, and prints only to the standard streams.

## Alternatives considered

- **Ask the running agent over a socket.** It needs a protocol and a permission model that the agent does not have, and it would answer only for the host that runs the agent. A recorded trace can be read after the host is gone.
- **Add the forecast to `replay`.** `replay` re-runs the observers and reproduces what the agent did, and `predict` answers what would be said at the end of the trace with settings the operator chooses. They stay two commands over the same files.
- **Use the wall clock as the present.** A trace that is a day old would then be extrapolated across the day, and two runs would not agree.

## Consequences

- **Positive:** the forecast can be repeated on a copy of a trace from another host, the reason for a missing series comes from a record that already exists, and the exit code lets a script act.
- **Negative:** the answer is as old as the trace, a recorder that is off leaves nothing to read, and the command cannot see a collector that was never declared in the status file.
- **Follow-ups:** a mode that follows a trace as it grows, once the recorder has a way to say that a round is complete.
