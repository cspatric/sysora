# The Bench

The Bench is the part of the project that measures detectors on labeled runs, under one protocol, and that checks that a change does not raise the cost of the agent. It is built from the Lab, which injects faults and records runs, the definition in `bench/`, the baselines and the report in `sysora-ml`, and the checks of cost, robustness and portability in `sysora-lab`. This page says what exists, how to run it, and what the first runs showed. [Evaluating a detector](evaluation.md) describes the scoring, and [the research plan](research-plan.md) describes what the experiments are for.

Every result below was made on one laptop, shared with other work, with unprivileged mechanisms only. It is a one-host result. It says nothing about a server, a virtual machine or another kernel.

## What exists

| Part | What it is | Where |
| --- | --- | --- |
| Definition | Environments, workloads with train, validation and sealed splits, 22 faults, a campaign, the baselines and the protocol, as validated TOML | `bench/`, [its README](../bench/README.md) |
| Runner | The guard, the fault planner, the workload generators, the agent in its own namespaces, the timeline writer and the clean-up | `crates/lab` |
| Catalog | 22 faults, 20 of which can run on the development laptop | `bench/faults` |
| Baselines | B0 is the agent with models off, B1 static thresholds, B2 a seasonal baseline with a robust residual, B3 an isolation forest that needs an optional extra, B7 an oracle that reads the timeline. B4 and B6 are interfaces with evaluation hooks and no model. B5 is not built | `ml/src/sysora_ml/evaluation`, `bench/benchmark.toml` |
| Metrics | Recall and delay without point adjustment, false alarms per host day at a fixed recall, flapping, calibration error and interval coverage, with bootstrap intervals and a paired protocol | `ml/src/sysora_ml/evaluation` |
| Report | `sysora-ml report` writes Markdown and JSON, reproducibly, and refuses to compare runs of different agents | `ml/src/sysora_ml/bench` |
| Cost | `sysora-lab overhead` for E1, and `compare-cost` for the check of a change | `crates/lab/src/overhead` |
| Robustness | Chaos tests on fake hosts and a system call audit for E11 | `crates/lab/tests/chaos.rs`, `crates/lab/src/audit` |
| Portability | A snapshot of the files the collectors read, with a capture tool and a test, for E12 | `crates/lab/src/snapshot`, `crates/lab/tests/snapshots` |

## The guard

`sysora-lab` refuses to inject anything unless two things are true: you passed `--disposable`, and a marker file that you made on this host with `sysora-lab mark` exists. The marker holds a digest of the machine id, so a copy from another host is refused. It then reads the host's own state, through the same `HostPaths` as the agent, and refuses a host that looks like a server: running container scopes or Kubernetes pods, more than 60 running system services, more than three TCP ports that listen beyond loopback, a load above half a core per core, or less than 2 GiB or a tenth of the memory available. A rule can be accepted with `--accept RULE=REASON`, and the manifest of every run lists what was accepted and why. See [ADR 0049](adr/0049-lab-injects-only-what-it-starts-on-a-marked-host.md).

The development laptop runs containers of its owner, so the container rule had to be accepted for the runs below. The Lab starts and stops only its own scopes and namespaces, and it does not touch the containers.

## How a run works

The agent of a run starts in its own user and mount namespace, with `timeout` as a deadline, and in a network namespace too for a network fault. Filesystem faults mount a bounded `tmpfs` in that namespace, so the agent sees the mount and the host does not. Faults that need a limit run in a user-level systemd scope with `MemoryMax`, `CPUQuota` or `TasksMax`, and a `RuntimeMaxSec` that ends them if the runner dies. Each workload also has a deadline of its own. The timeline records the namespaces of the agent, and the fault windows, the mechanism class, the domains and the entities of each fault.

The three phases are a lead with the agent alone, the fault, and a tail. The agent has one configuration for all runs: models off, the recorder on, the cgroup collector reading the scopes of the Lab, `tmpfs` among the measured filesystems and the loopback interface measured. The manifest of a run holds a digest of that configuration, so the report can refuse to mix runs made with another one.

## Commands

```console
sysora-lab validate --bench bench
sysora-lab catalog --bench bench
sysora-lab mark --marker FILE --note TEXT
sysora-lab check --disposable --marker FILE
sysora-lab run --disposable --marker FILE --agent sysora --out DIR --name NAME --fault cpu-runaway
sysora-lab campaign --disposable --marker FILE --agent sysora --out DIR --campaign laptop-short --runs 2
sysora-lab overhead --disposable --marker FILE --agent sysora --work DIR --out overhead.json
sysora-lab compare-cost --base base.json --head head.json --threshold 10
sysora-lab audit --agent sysora --work DIR --out audit.json
sysora-lab capture --out DIR --name NAME
sysora-lab clean
sysora-ml report DIR --out OUT --sysora sysora --overhead overhead.json --support DIR/support.json
```

`run` takes `--fault ID` more than once, and `ID@SECONDS` delays a fault inside the fault phase, which makes a mixed run. `--conditions FILE` appends the `[[condition]]` tables of known conditions to every timeline. `campaign --list` prints the runs without starting them.

## Faults that cannot run here

The catalog has 22 faults. `catalog` and the file `support.json` of a campaign say which can run on the host, and why not. On the development laptop two cannot:

- `io-limit` needs the `io` controller, which the user manager does not delegate.
- `hung-mount` needs a FUSE server that stops answering. The runner does not build one.

On a host where a namespace cannot be made, or where traffic control does not work in one, the faults that need them are unsupported too, and the probe says so.

## Splits

Only the training workloads run here. The validation and the sealed workloads name real programs, and none is installed on the laptop or downloaded. No held-out result exists.

## Overhead, E1

`sysora-lab overhead` starts a scenario, runs it for a fixed time with the agent and without it, in pairs, and alternates which of the two runs first. For each run it records the load average before and after, and a run is unreliable when the load per core is above 0.5 at either moment. An unreliable run takes its whole pair out of the summary. The summary holds bootstrap intervals of 95% with 2,000 resamples, and a value that could not be computed is absent.

| Scenario | What runs | Agent CPU, share of one core | Agent resident memory | p95 latency change with the agent |
| --- | --- | --- | --- | --- |
| idle | nothing | 0.10% [0.10, 0.10] | 6,818 KiB [6,787, 6,849] | none, no requests |
| web | 4 connections and 200 requests a second on the loopback interface, 4,000 requests a run | 0.10% [0.10, 0.10] | 6,830 KiB [6,803, 6,855] | -0.03% [-4.39, +4.04] |
| memory held | the web load and 1,024 MiB held by a process | 0.11% [0.10, 0.12] | 6,795 KiB [6,772, 6,818] | +5.77% [-2.99, +15.93] |

Conditions: one laptop with 8 cores and 19,736 MiB, a release build of the agent `0.1.0-alpha.3` of this tree, a one second interval where the default is ten seconds, the recorder on, no model pack, 10 pairs of 20 seconds for each scenario, 2026-12-19. The load average was 0.54 at the start and 0.04 at the end, and all 30 pairs were reliable. The agent had 10 threads in every run, about 2.7 wakeups a second, counted as voluntary context switches, and wrote about 2.8 kB a second.

What the table does not show:

- The CPU share is read from `/proc` in clock ticks of 10 ms, so over 20 seconds its resolution is 0.05%. The identical bounds of the first rows are that resolution, not a narrow interval.
- The p95 latency of the web load was 0.26 ms without the agent. The intervals of the change are wide, from -4.4% to +16%, and they include 1%. The acceptance of E1 asks for a change below 1% with an interval that excludes 1%, and these runs are too short and too noisy to decide it. It is not met, and it is not failed either.
- The third scenario holds 1,024 MiB on a host that had several gigabytes free. It does not push the host into reclaim, so it is not a memory-pressure test.
- The second half of E1, with every budget halved and the governor, is not run: there is no governor.
- One laptop is not R2 or R4. The acceptance is stated for those hosts.

A first version of the web workload measured a latency of 41 ms, which is the delayed acknowledgement of two small writes. The server now answers in one write, and the table above is from the second version. The first measurement was discarded.

## Laptop campaign, round 1 and five fault-free runs

One short campaign of the `laptop-short` definition was run on the development laptop, with the agent `0.1.0-alpha.3` (release build, binary sha256 `d17493926e733340eb9b6453d67cee7c1ad92ed03660e06fe441cfb64a8170ff`), a one second interval, the models off, the `container-runtime` guard rule accepted because the laptop runs containers that the Lab never touches, and the root filesystem declared as a known condition because it is nearly full. Each run had 75 seconds of lead, 40 seconds of fault and 35 seconds of tail, and the runner waited for the load to settle between runs. The 20 faults that this host supports ran once each, which is round 1 of 2. Five fault-free runs were made afterwards, on the same agent build and the same settings, one after the other with `sysora-lab run` and no fault, because `sysora-lab campaign --only` skips the controls.

The campaign was meant to have two rounds, five fault-free runs and two mixed runs. It stopped during `dependency-failure-1`, the 20th run, because the disk that holds the traces went read-only after write timeouts in the kernel log. That run has no `run.toml` and is not scored. Of the 20 runs of round 1, 19 completed. Round 2 and the mixed runs were not made, and there is no run of `dependency-failure`. The tables below come from `sysora-ml report` over the 19 complete fault directories and the 5 fault-free ones (24 runs, 1.000 trace hours, 0.526 hours outside every fault window and its tolerance), with `--overhead` and `--support`. The `scenario` of the five fault-free `run.toml` files was set to `fault-free` by hand, because `sysora-lab run` leaves it empty and the report refuses an empty one; a campaign writes that value itself. The traces stay outside the repository.

| Detector | Faults detected | Recall at 95% | Precision at 95% | Median delay |
|---|---|---|---|---|
| B0, the default rules of the agent | 15 of 19 | 0.789 [0.600, 0.950] | 0.767 [0.617, 0.926] | 5.9 s [2.9 s, 25.9 s] |
| B1, robust z-score | 17 of 19 | 0.895 [0.750, 1.000] | 0.446 [0.259, 0.653] | 2.9 s [2.9 s, 4.9 s] |
| B2, seasonal decomposition with a robust residual | 16 of 19 | 0.842 [0.667, 1.000] | 0.548 [0.351, 0.740] | 2.9 s [2.9 s, 4.9 s] |
| Oracle | 19 of 19 | 1.000 | 1.000 | 0.0 s |

What the table does and does not say:

- **The intervals are over 24 runs: 19 of 19 different faults and 5 without a fault.** Each class has one to three runs, so the per class tables of the report carry no interval, and no claim about one class rests on them. B0 did not detect `descriptor-exhaustion`, `network-delay` and `network-bandwidth-cap`, and one of the two `memory-growth` runs, and B1 and B2 detected the two network faults. B1 and B2 missed `oom-kill` and `descriptor-exhaustion`, and B2 missed `process-exhaustion`. Those are single runs.
- **False alarms per day, measured over 0.208 hours of fault-free time.** Each of the five fault-free runs lasted 150 seconds, so 12.5 minutes in all, and the figures are a measurement of a short time on a busy laptop, not a daily rate. In those runs B0 raised 3 alerts, which is 345.60 false alarms per day [115.20, 576.00] at 95%, B1 raised 65 (7487.97 per day [3571.18, 11750.35]) and B2 raised 51 (5875.18 per day [2879.99, 8870.35]). Pooled with the time outside the fault windows of the 19 fault runs, the figures are 137.00 [0.00, 258.30] for B0, 2968.34 [585.84, 5318.64] for B1 and 2329.01 [426.07, 4116.84] for B2. The earlier version of this table showed 0.00 for every detector because it had no fault-free run.
- **What the agent raised in the fault-free runs.** The five agent directories hold 11 findings: 5 `storage.filesystem_full`, 4 `storage.filesystem_forecast` and 2 `storage.write_latency_anomaly`. The first two are about the root filesystem of the laptop, which was at 95.9% when the runs started; the runs declare it as a known condition, and the report does not use known conditions to leave alerts out, so those alerts count as false alarms. A host with a healthy disk would not have raised them, so the B0 figure is high for the cause that this laptop has, and it says nothing about another host. The disk latency finding was a spike to 0.09 s against a baseline of 0.0005 s.
- **B1 and B2 beat B0 on recall and lose on precision**, and none of the paired differences is significant after the Holm-Bonferroni correction. The differences are small against 24 runs.
- **B2 never used its seasonal component.** The traces are far shorter than the periods it tries, so B2 here is a robust trend with a median absolute deviation residual.
- **B3** was not run because scikit-learn is not installed, **B4** and **B6** because no model is available on this host, and **B5** because the diagnosis tools it needs do not exist yet.
- **Nothing here is a held-out result.** All 24 runs are in the training split. The agent was not tuned on them, but the Lab definition was written after the faults of the earlier campaigns were known.
- **The runs are only comparable to each other.** They come from one host, one kernel and one agent build. The agent cost over the 24 runs was 0.144% of one core on average [0.141, 0.147] at 95%, 6.85 MiB of resident memory on average with a highest 95th percentile of 7.35 MiB, and 10 to 11 threads.

To reproduce the table, run the campaign with `sysora-lab campaign` and score it with `sysora-ml report`, as in [Commands](#commands). The run directories of this campaign are on the laptop and not in the tree, so the numbers were measured once and the tree does not hold the data to repeat them.

## Robustness and system calls, E11

The chaos cases are in `crates/lab/tests/chaos.rs`, they run on fake host trees, and the nightly workflow runs them. They cover:

- a process table of 100,000 entries, as 100,000 directories under the fake `/proc`. No collector reads them, so the test shows that a round does not scan the table, and not what parsing 100,000 entries would cost;
- cgroup churn, with the cgroups that a wildcard selects created and removed on every round for 40 rounds, a few dozen at a time, and the cap respected. The plan asks for 1,000 a second and this is not that rate;
- a clock that jumps back by an hour and forward by a day;
- a sink on `/dev/full`, which counts the failed writes and keeps going.

A hung mount needs a FUSE server and is not covered. A blocked output, such as a pipe with no reader, is not covered. The fuzzing of every parser for an hour is not part of this work.

`sysora-lab audit` runs the whole agent under `strace -f` for a time and lists every program executed after the agent itself, every write to a path outside the run directory, and every connection. On 2026-12-19 a run of 30 seconds traced 1,199 calls of the kinds listed in `crates/lab/src/audit/run.rs`, with no program executed, no write outside the run directory and no connection, which the audit calls clean. One short run of one build on one host is a check of the tool and a first look, not the evidence that the acceptance asks for.

## Portability, E12

A snapshot is a directory with the files the collectors read, scrubbed, a manifest, and the expectation of what the collectors emit and which of them are not healthy. `sysora-lab capture` writes one from the running host. It replaces the host name, the machine id, the user name and the home directory, masks public addresses and hardware addresses, drops the mounts that name snaps, containers, home directories and run directories, and refuses to write a tree in which its own leak check still finds one. The test in `crates/lab/tests/snapshots.rs` runs the collectors on every committed snapshot, compares the result with the expectation, and scans the files again.

One snapshot is committed: the development laptop, Ubuntu 24.04, kernel 7.0, cgroup v2, 50 files. The collectors emit 65 metrics from it, and the filesystem collector is degraded, because the mounts name paths that are not in the snapshot. That is a limit of a copy, and the expectation records it. No snapshot of another kernel, of a distribution with another userland, of cgroup v1 or of a musl host exists, and none could be made here. A container on this host shares the kernel and the procfs of the host and the only images present locally are private, so none was run. The acceptance of E12, six combinations, is not met.
