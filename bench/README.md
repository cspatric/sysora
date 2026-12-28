# Sysora Bench definition

The data of the benchmark. Nothing here is a result: results come from runs, and `docs/bench.md` says how to make them and shows the ones that were made. `sysora-lab validate --bench bench` loads every file below and refuses an unknown key, a value out of range, an id that does not match its file name and a reference that does not resolve.

| Path | What it holds |
| --- | --- |
| `benchmark.toml` | The id and version, the metrics, the protocol (runs per interval, bootstrap level, resamples, cost threshold) and the baselines with their status |
| `environments.toml` | The environments, and which of them can run on the host that holds this checkout |
| `workloads.toml` | The workloads with their split: `train`, `validation` or `test`, which is sealed |
| `faults/<id>.toml` | One fault: mechanism class, domains, workloads, tolerance before and after, the shortest useful fault window and the injection parameters |
| `campaigns/<id>.toml` | A campaign: the environment, the interval, the three phases, runs per fault, fault-free runs and mixed runs |

## Splits

The generators in the `train` split are small, documented programs in the `sysora-lab` binary. The `validation` and `test` splits name real programs. None of them can run on the laptop of the first campaign, and each says why. The sealed split is for a final run, once, after the models and the thresholds are fixed. No result exists for either held-out split.

## Adding a fault

Copy a file in `faults/`, change the id and the file name together, choose a mechanism class from the list in `crates/lab/src/definition/fault.rs`, and run `sysora-lab validate`. A new kind of injection needs a planner in `crates/lab/src/plan` and a verdict in `crates/lab/src/engine/support.rs`.

## Results

`bench/results/` is not created by the Lab. Traces carry the host name and stay outside the repository. A table of results goes in `docs/bench.md` with the host, the agent, the interval and the date it was made.
