# 0016. Traces as the input of the analysis

- **Status:** Accepted
- **Date:** 2026-12-14
- **Deciders:** Project owner

## Context

[Experiment E0](../research-plan.md#e0-recorder-replay-and-baselines) needs a run to be recorded and replayed, so that every claim about a detector, a baseline or a model can be checked again and so that the first training data exists. Replay must be deterministic, cheap enough to leave on, and small enough to keep for days on a host with 2 to 4 GB of RAM.

The agent's round has two halves. The collectors read the kernel and produce samples. The analysis, which is the store, the observers, the incident tracker and the sinks, turns samples and a time into records. The analysis takes its time as an argument and depends on nothing else but its configuration. Where the cut is made decides what a replay can test.

## Decision

We will record the input of the analysis: for each round, the samples and the series interruptions, written as JSON lines with each series declared once and referred to by number. A replay runs the analysis on those rounds under any configuration, through `Agent::replay`, with the boot identifier, the resource and the interval taken from the trace header.

Each file holds the rounds of one run and starts with a header, so that any rotated file replays alone. The writer never appends to the file of an earlier run. The reader refuses what it cannot interpret and tolerates only a last line cut short.

## Alternatives considered

- **Record the files the collectors read.** A replay would then test the collectors as well. It was rejected for now: the snapshots are far larger, they depend on the kernel version, and the collectors have their own fixtures and damaged-file tests. The analysis is where the research questions are.
- **Record the records.** The sinks already do. A replay of records tests nothing, because the observers are not run again.
- **One line per sample.** Simple, but each line repeats the metric name, the unit and the labels, which is roughly a hundred bytes against a pair of numbers. The dictionary makes a round about two kilobytes, and the file stays readable with `jq` and a few lines of Python.
- **A binary or columnar format.** Smaller and faster to read. It adds a dependency and takes away inspection by eye. The measured size is 19 megabytes a day at the default interval, which does not justify it yet.
- **Replay by running the live agent against a fake host.** It reproduces the collectors but needs a fixture per scenario and runs at wall-clock speed.

## Consequences

- **Positive:** a run can be replayed any number of times under different rules, thresholds and model packs, with identical output for identical inputs. The cost is about 23 microseconds a round. The same file is the training data for the self-supervised encoder, readable without Rust.
- **Negative:** a replay cannot find a defect in a collector. A trace carries label values such as mount points and host names, so it is sensitive. The format is a commitment: the schema number exists so that it can change, and old readers refuse a newer schema.
- **Follow-ups:** measure replay speed on a multi-day trace and the recorder's memory with a finer tool. Add entity events when the entity layer exists. Decide on compression and integrity checks for rotated files before traces are shared. Revisit the format if the daily size becomes a constraint.
