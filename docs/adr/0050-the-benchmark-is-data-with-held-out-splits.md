# 0050. The benchmark is a set of data files with held-out splits and an honest status

- **Status:** Accepted
- **Date:** 2026-12-19
- **Deciders:** Project owner

## Context

[Experiment E0](../research-plan.md#e0-recorder-replay-and-baselines) asks for baselines compared under one protocol, and the later experiments ask for results on workloads and hosts that the models did not train on. A benchmark that lives in scripts cannot be validated, cannot be reviewed as data, and cannot say which part of it did not run.

## Decision

We will keep the benchmark as strict TOML files under `bench/`: the environments, the workloads with their split (train, validation or sealed test), one file per fault with its mechanism class, domains, tolerance window and injection parameters, the campaigns, and the baselines with a status of `implemented`, `interface-only` or `not-built`. `sysora-lab validate` loads all of it, rejects unknown keys, ranges outside the bounds and cross references that do not resolve, and refuses a fault that uses a workload that is not a training workload that runs here. A workload or an environment that cannot run on the host says `cannot-run-here` with a reason, and a program workload can never claim to run here. The report refuses to compare runs of different agent versions, binaries or configurations, and a result that was not measured is absent, never zero.

The protocol is fixed in the same file: at least five runs for an interval, 95% bootstrap intervals, and a 10% threshold for a rise in cost.

## Alternatives considered

- **Definitions in Python or Rust code.** They cannot be read by a reviewer who does not know the language, and a change would not show up as a data change.
- **One large file.** A fault change would conflict with every other change. One file per fault keeps the history of each fault.

## Consequences

- **Positive:** the validation and test splits exist as definitions before any model sees them. A reviewer can see which workloads are held out and which cannot run here.
- **Negative:** only the training generators run on the laptop. The validation and sealed workloads are definitions without a run, so no held-out result exists yet.
- **Follow-ups:** write the validation and test workloads, and run them on R2 and R4. Until then no claim about generalization can be made from this benchmark.
