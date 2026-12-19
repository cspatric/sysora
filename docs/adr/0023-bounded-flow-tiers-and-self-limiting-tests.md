# 0023. Bounded sink queues, history tiers, saved baselines and tests that find unbounded structures

- **Status:** Accepted
- **Date:** 2026-12-18
- **Deciders:** Project owner

## Context

[ADR 0022](0022-governor-and-source-schedules.md) lets the agent degrade by reading less. Three things around it were still open. Delivery to sinks ran inside the round, so one slow sink could hold every other one and the next round. The store kept one hour of raw points, so a trend of a day or a week, which the forecasts and the E3 criteria need, was not available, and a restart threw away even that. And nothing stopped a new queue or cache from growing without a limit, because a bound was a number in the code that nobody listed.

Facts that bear on the choice:

- A host of 2 GB to 4 GB cannot pay for a second copy of the raw history. A long horizon has to be coarse.
- A coarse bucket that keeps only a mean hides a short spike, which is what an observer looks for.
- A queue that blocks gives a slow disk the power to stop observation. A queue that drops must say how much it dropped.
- A file that the agent reads at start is input from the outside. It can be old, truncated or from another version.
- A test cannot find a structure that nobody declared. It can only keep declared ones honest.

## Decision

- **A queue and a worker for each sink.** Every sink has its own bounded queue (`flow.sink_queue_records`, 1024 by default, at most 16384) and its own thread. The round hands its records to the queues and does not wait for delivery beyond `flow.settle` (250 ms) for a sink that was idle. A full queue drops the oldest record or the newest one (`flow.drop`) and counts the drop per sink in `agent.sink_dropped_total` and in the cap `flow.sink_queue_records`. Stopping waits for the queues for `flow.flush_timeout`, gives up on a sink that does not finish and counts its records as abandoned. The depth, the drops, the latency of the last delivery and the CPU of each worker are series, and the fullest queue is one of the governor's inputs.
- **A quota for each owner.** The store tracks who ingested each series. `store.owner_quota` bounds the series of one owner, and a sample over it is rejected and counted in the cap `store.owner_quota`, with the other owners untouched. It is off by default, because a quota that is too small would silently starve a source, and the global limit already bounds the total.
- **Tiers that keep the extremes.** `store.tiers` records, for a list of metrics, buckets of 1 minute for 24 hours and of 10 minutes for 7 days, each with minimum, maximum, sum and count in 32 bytes. For 64 series that is at most 4.78 MiB, which fits the 6 MiB that the budgets page set. This replaces the first plan of 14 days at 5 minutes in 16 byte points, which could not keep a spike. The governor suspends the tiers at Minimal and Safe. The tiers are on by default and are checked against `MAX_DECLARED_BYTES` when the configuration is validated.
- **Baselines in a file.** `store.baselines` writes the tiers to one file, with a header that holds the schema and the SHA-256 of the content, by writing a temporary file and renaming it, every `save_every` and when the agent stops, never while the tiers are suspended and never larger than the 32 MiB that are read back. It reads the file at start with a size limit, checks the header, the checksum and that the resolutions match, and imports only buckets that pass the same checks as live data. A file that fails any step is ignored with its reason in the status file and replaced by the next save. It is off by default, because the agent of a regular user cannot write the default path, and the example for the systemd unit turns it on. The format is JSON with one array per bucket, so a person can read it and the 64 full series take about 5 MB.
- **A registry of bounds.** `sysora_agent::bounds(config)` returns every queue, buffer and cap with its limit, unit, memory, what happens when it is full and where that is counted. Tests keep it equal to the table of `docs/budgets.md`, check that no entry lacks a limit, a unit, an outcome or a counter, check that every cap that counts in `agent.caps_hit_total` is declared by the running agent, and overfill the series caps. A new structure has to be added to the registry and to the table in the same change, and review has to look for that, because a test cannot find what is not declared.
- **A footprint test that cannot flake.** One test runs 1400 rounds on a fixture host and fails when the resident size grows by more than 24 MiB after the first 400. The margin is large on purpose: it runs in a debug build next to other tests, and it exists to catch growth with time, not to measure a size. Another test sums the declared memory of the default configuration and keeps it under the 100 MiB envelope. Speed is measured by a benchmark binary and not by a test, because a time limit in a test fails on a busy CI machine.

## Alternatives considered

- **Keep delivery in the round and give each sink a timeout** — a timeout cannot interrupt a blocked write, so the round would still wait for it.
- **An unbounded queue with a memory check** — it moves the failure from a drop that is counted to an out-of-memory kill that is not.
- **Raw history for a week** — 7 days at 10 seconds is 60,480 points per series, 944 KiB at 16 bytes, so 4096 series would need 3.8 GiB.
- **Means only in the tiers** — it halves the bucket, and a spike of one minute disappears into a mean of ten.
- **A binary baseline file** — it would be smaller, but this one is a sixth of its limit, and a text file is easier to inspect and to corrupt in a test.
- **Discover the bounds by reflection** — Rust has none. A registry that is checked against the documentation is the closest thing.

## Consequences

- **Positive:** a slow sink costs drops that are counted and never a late round. The agent keeps a week of coarse history, with extremes, that survives a restart when the operator turns the file on. Every bound is in one list that the documentation must match.
- **Negative:** records can be dropped for a slow sink, which is a choice that the operator makes with `flow.drop`. The tiers hold only listed metrics. A registry can be forgotten. The footprint test does not prove a size.
- **Follow-ups:** an observer that reads the tiers, so forecasts can use the week, is not built. The shares of the memory table are targets until [experiment E1](../research-plan.md#e1-overhead-and-budget-enforcement) runs on the reference hosts. The adaptive cadence is not built.
