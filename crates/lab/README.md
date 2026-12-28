# sysora-lab

The Lab and Bench runner of Sysora. It injects faults into a disposable host with unprivileged mechanisms only, records the run with a recording agent, writes the timeline that says when each fault started and ended, and removes everything it started.

The crate holds:

- the benchmark definition format and its validator: faults, workloads, environments, campaigns, splits and baselines, all as committed TOML files under `bench/`
- the guard that refuses to inject faults unless the host is marked disposable and does not look like a server
- the fault catalog, the workload generators, the runner and the campaign driver
- the overhead runner (E1), the syscall audit (E11) and the snapshot capture tool (E12)

The `sysora-lab` binary is the command line of the crate. `docs/bench.md` describes the benchmark and `docs/evaluation.md` how a run is scored.

```console
sysora-lab validate --bench bench
sysora-lab check --marker /path/to/disposable.toml
```
