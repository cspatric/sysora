# Evaluating a detector

`sysora-ml evaluate` scores the alerts of a detector on a recorded run. It is the measuring half of [experiment E0](research-plan.md#e0-recorder-replay-and-baselines): the [recorder](recording.md) provides the data, and this page says how a result is computed. The code lives in `ml/src/sysora_ml/evaluation/` and has no dependencies outside the standard library.

## What a run is

A run is three files:

| File | Made by | Holds |
| --- | --- | --- |
| Trace | `sysora` with the recorder on | The samples of every round |
| Timeline | A person, or `scripts/lab-run.sh` | The faults that were injected, with their onset, end and tolerance |
| Alerts | `sysora replay --format json`, or a baseline | The findings that a detector raised on the trace |

The timeline is ground truth, and nothing here infers it. `scripts/lab-run.sh` writes it for the four faults that it injects, `cpu-burn`, `memory-cgroup`, `memory-leak` and `io-saturation`. For any other fault it is written by hand, from what an operator did on the host.

```toml
schema = 1

[tolerance]
before_seconds = 30
after_seconds = 120

[[fault]]
id = "fill-1"
mechanism = "disk_fill"
onset = 2026-12-14T13:40:00Z
end = 2026-12-14T13:55:00Z
domains = ["storage"]
entities = ['fs.used_percent{mount="/data"}']

[[fault]]
id = "leak-1"
onset = 1797255900000
end = 1797256500000
before_seconds = 0
```

A host can have a real problem that nobody injected, such as a filesystem that is nearly full. A detector that reports it is right, and counting it as a false alarm would punish it for that. A `[[condition]]` names such an alert by domain, by metric, or by both, and optionally by a time range, and the alert is then ignored: it is not counted as relevant, spurious or unattributed, and the report counts it apart. A condition that names neither a domain nor a metric is refused, because it would hide every alert. An alert that matches a condition is ignored even inside a fault window, so a known condition never counts as detecting an injected fault.

```toml
[[condition]]
id = "storage-full-before-the-run"
domains = ["storage"]
metrics = ["fs.used_percent"]
```

Times are unix milliseconds or dates with a zone. A date without a zone is refused, because it can be read two ways. The tolerance is the window before the onset and after the end in which an alert still counts, because an effect can precede or lag its cause. The windows are part of the benchmark and are committed with it. `domains` limits which alerts count as relevant, and an empty list admits any domain.

## Making a run

`scripts/lab-run.sh` makes one run with a known cause on the machine it runs on. It starts the agent with the recorder on, at a one second interval unless `SYSORA_LAB_INTERVAL` names another number of seconds from 1 to 60, waits for a quiet lead period, injects one fault, waits again, and then writes the timeline and the replay alerts next to the trace:

```console
$ scripts/lab-run.sh target/release/sysora cpu-burn runs/cpu-burn-1 120 90 90
```

The arguments after the output directory are the lead, the fault and the tail in seconds. Without them they follow the interval, so that a model window of 30 points is ready before the onset: 36, 30 and 18 intervals, and never less than 120, 90 and 90 seconds. At one second that is 120, 90 and 90, and at ten seconds 360, 300 and 180. A model is only valid at the interval of its training data, so record at the interval the agent will run, which is ten seconds by default, and do not resample a trace. The faults are small on purpose, because the script runs on a real host:

| Fault | What it does | Domain of a relevant alert |
| --- | --- | --- |
| `cpu-burn` | Three busy loops per core at the lowest priority | `cpu` |
| `memory-cgroup` | A service under a 256 MiB limit that fills 240 MiB of tmpfs, so only the service is pressed | `container` |
| `memory-leak` | A service that fills tmpfs in equal steps every second over the whole fault, until host memory used has grown by `SYSORA_LAB_LEAK_PERCENT` of the total, 40 by default and at most 70, and frees it at the end. The size is also kept below the free memory less a floor of a tenth of the total and at least 2 GiB, and below the free space of `/dev/shm`. The service has no swap and a memory limit of that size, and it stops growing while available memory is below the floor | `memory` |
| `io-saturation` | Four readers of a 2 GiB file with direct I/O, written before the agent starts, and one writer of small synchronous writes that stops after `SYSORA_LAB_IO_WRITE_MIB` MiB, 2048 by default. Both files are in the run directory and are removed at the end | `storage` |
| `none` | Nothing, for a fault-free run | none |

The onset and the end come from the clock at the moment of injection, and the tolerance is 15 seconds before and 120 seconds after, because the load average lags a burst, or 2 and 12 intervals when those are longer. `memory-leak` and `io-saturation` also leave `fault-size-mib`, the memory the leak was sized for or the cap on the bytes written. `SYSORA_LAB_CONDITIONS` names a file of `[[condition]]` tables to append to the timeline, and a value that is not a readable file is refused with exit code 2 before anything starts. The fault is stopped and its file is removed when the script exits, also on failure.

This is not the fault catalog of the research plan. It has four faults and no disk fill, network or process faults, which need more care on a host that is not disposable. An `io-saturation` run writes about 2 GiB plus its write cap to the disk, which counts against the endurance of an SSD.

## Running a campaign

`scripts/lab-campaign.sh` repeats `lab-run.sh` over a list of faults and a number of fault-free runs, so that a detector is scored on enough runs to get an interval:

```console
$ scripts/lab-campaign.sh target/release/sysora runs
```

The arguments are the binary and the output directory, and then the runs per fault and the fault-free runs, which default to 5 and 3. Each count is an integer from 0 to 9999, and they cannot both be zero. Five is the fewest runs for which the report gives an interval. `scripts/lab-campaign.sh target/release/sysora runs 8 4` makes 20 runs. The script refuses to start, with exit code 2, when the output directory exists and is not empty, so a campaign never overwrites another, when the binary is not an executable file, when `lab-run.sh` is not an executable file next to the script, and when `SYSORA_LAB_CONDITIONS` names a file that cannot be read, as `lab-run.sh` does too.

`SYSORA_LAB_FAULTS` names the faults, separated by spaces, and defaults to `cpu-burn memory-cgroup`. A name that `lab-run.sh` does not inject is refused with exit code 2. `SYSORA_LAB_INTERVAL` sets the interval of every run, and is refused in the same way outside 1 to 60. The runs go in a fixed order: for each number from 1, the faults in the order given, and last the fault-free runs. Each one has its own directory, `<fault>-<number>`, with the files that `lab-run.sh` writes, and the campaign adds nothing else:

```text
runs/
  cpu-burn-1/
  memory-cgroup-1/
  cpu-burn-2/
  memory-cgroup-2/
  ...
  none-1/
  none-2/
  none-3/
```

A directory holds `sysora.toml`, `trace.jsonl`, `agent.log`, `timeline.toml`, `alerts.jsonl` and `replay.log`, and a `memory-cgroup` run also leaves `onset` and `end`. Score the campaign by giving `sysora-ml evaluate` one `--run` for each directory, as in [Running it](#running-it). `SYSORA_LAB_CONDITIONS` applies to every run, so the same known conditions are appended to every timeline.

The lead, the fault and the tail are those that `lab-run.sh` derives from the interval: 120, 90 and 90 seconds at one second, the values of the example above, and 360, 300 and 180 at ten seconds. The script prints a line when each run starts and ends and a summary at the end. A failed run does not stop the campaign: the script runs the rest, lists the failed runs, and exits with code 1. An interrupt, Ctrl-C or SIGTERM, stops the run in progress, which cleans up after itself, starts no other, and exits with 130 or 143. The duration is:

```text
(faults * runs_per_fault + fault_free_runs) * (lead + fault + tail + start_up)
```

The start-up is the few seconds that a run spends outside the three phases: the `memory-cgroup` fault waits 3 seconds more than the others, and the agent has to start and the trace to be replayed. With the defaults that is 13 runs of 300 seconds plus the start-up, about 65 minutes. Leave the host alone for that time, because the lead has to be quiet and the faults load it. On a laptop, keep it on mains power and stop it from sleeping, for example with `systemd-inhibit --what=sleep:idle:handle-lid-switch scripts/lab-campaign.sh ...`.

**Verify.** `memory-leak` and `io-saturation` were each run once by hand on one laptop, at one second with phases of 20, 30 and 20 seconds. The leak grew by 4.7 GiB and freed it, and the I/O fault raised the I/O pressure to 65% over ten seconds and wrote about 2.5 GB with a write cap of 256 MiB. Both left no service and no file behind. The refusals of a bad interval and of an unknown fault were run by hand. At ten seconds, `lab-run.sh` then made the 80 runs of the [`sysora-trained` pack](../models/sysora-trained/README.md#data) in four virtual machines, 20 of each of `memory-leak`, `io-saturation` and `cpu-burn` and 20 without a fault, driven by the script that became `lab-vms.sh`, below, and not by `lab-campaign.sh`.

### In four virtual machines

`scripts/lab-vms.sh` runs a campaign in four [multipass](https://canonical.com/multipass) virtual machines on one workstation. That is how the runs of `sysora-trained` were made ([a second run](training.md#a-second-run)):

```console
$ scripts/lab-vms.sh target/x86_64-unknown-linux-musl/release/sysora runs 5
```

The arguments are a static binary, the output directory and the number of rounds, 5 by default. The machines are `sysora-lab-1` to `sysora-lab-4`, or another prefix in `SYSORA_LAB_VM_PREFIX`, two with 2 cores and 4 GiB of memory and two with 4 cores and 6 GiB. The script launches the ones that do not exist, from the image in `SYSORA_LAB_IMAGE`, 24.04 by default, starts the others, and copies the binary and `lab-run.sh` into each.

A round has four slots. In each slot every machine runs `lab-run.sh` with a different fault of the four in `SYSORA_LAB_FAULTS`, by default `memory-leak io-saturation cpu-burn none`, so that only one machine at a time saturates the disk that they share. After four slots each machine has run each fault once. `SYSORA_LAB_INTERVAL` sets the interval, 10 seconds by default.

Each run is copied back to `<machine>-<fault>-<round>` in the output directory, next to the output of `lab-run.sh` in `<name>.out` and its exit status in `<name>.status`, and `campaign.log` lists the slots. The script refuses these, with exit code 2:

- an output directory that is not empty;
- `SYSORA_LAB_FAULTS` that are not four different faults of `lab-run.sh`;
- an interval outside 1 to 60.

It exits with 1 when a run failed, and leaves a failed run inside its machine. A run at ten seconds lasts 14 minutes, so a round takes about an hour. The machines keep running after the campaign: stop them with `multipass stop`.

**Verify.** The 80 runs of `sysora-trained` were made by this script before its options existed, with the same machines, slots and commands. In this form it ran one round at one second with its default faults: 16 runs, none failed, each with its trace and a timeline of its fault. The refusals of a bad fault list, of a repeated fault, of a bad interval and of an output directory that is not empty were run by hand, and none of them created a file.

## What is counted

An alert is one finding in the phase `raised`. Updates, clears and incidents are not alerts, so an episode counts once.

Each alert is one of three things:

- **Relevant**, when it falls in the window of a fault that admits its domain.
- **Unattributed**, when it falls in a window that does not admit its domain.
- **Spurious**, when it falls in no window.

An alert that matches a known condition is none of these.

| Metric | Definition |
| --- | --- |
| Recall | Faults with at least one relevant alert, over all faults |
| Precision | Relevant alerts over all alerts. An unattributed alert counts against it |
| False alarms per day | Spurious alerts over the days that no window covers. Overlapping windows are merged first |
| Detection delay | Time from the onset to the first relevant alert. It is negative for an alert in the lead tolerance. The report gives the median |

Point-adjusted scores are not used, because they reward a detector for a single hit inside a long event ([Kim et al.](https://arxiv.org/abs/2109.05257)). An alert outside the span of the trace is an error, since it means the alerts belong to another run.

## What is never shown as a number

A value that cannot be computed is printed as `unavailable`, with the reason. It is never zero. Recall needs faults, precision needs alerts, false alarms need time that no window covers, and the delay needs a detected fault.

Intervals are a seeded bootstrap over runs at 95%, and they need at least five runs, as the [statistical protocol](research-plan.md#statistical-protocol) requires. With fewer, the report prints the value and says why there is no interval. Comparing two detectors on the same runs is `paired_difference`, which resamples the runs of both together.

## Running it

```console
$ sysora replay --format json /var/lib/sysora/trace.jsonl > alerts.jsonl
$ sysora-ml evaluate --run trace.jsonl timeline.toml alerts.jsonl
```

```text
detector              alerts
runs                  1
faults                1 detected of 1
alerts                2 (2 relevant, 0 unattributed, 0 outside every window; 0 more ignored as known conditions)
fault-free time       0.000 days
recall                1.000  (no interval: an interval needs at least 5 runs and there are 1)
precision             1.000  (no interval: an interval needs at least 5 runs and there are 1)
false alarms per day  unavailable (the faults cover the whole trace)
median delay          2.0 s  (no interval: an interval needs at least 5 runs and there are 1)
```

That output comes from a real 61 second trace of a host whose two filesystems were nearly full, scored against a fault written to cover the whole trace. It shows the shape of the report and says nothing about how good the detector is.

Repeat `--run` for every run. `--format json` prints the same numbers for another tool, and `--seed` changes the bootstrap. The exit code is 2 for input that cannot be read.

### Comparing two detectors

`compare` scores the alerts of a run and a baseline on the same runs and prints both tables with the difference, paired by run:

```console
$ sysora-ml compare --run trace.jsonl timeline.toml alerts.jsonl
```

With a fourth file, the second detector is those alerts and not a baseline, so two configurations of the agent are compared on the same runs, such as the agent with a model pack and without it:

```console
$ sysora-ml compare --run trace.jsonl timeline.toml with-pack.jsonl without-pack.jsonl
```

Every run gives the second alerts or none does, and `--baseline`, which defaults to `b1`, does not apply when they are given. Either mistake is refused with exit code 2.

The difference is the first detector minus the second. Its interval resamples the runs of both detectors together, so a run that is hard for one is hard for the other, and it needs at least five runs. A statistic that one side cannot compute has no difference, and the report says why.

### Baseline B1

`--baseline b1` makes the alerts from the trace and takes no alert file:

```console
$ sysora-ml evaluate --baseline b1 --run trace.jsonl timeline.toml
```

B1 is the robust z-score of the [research plan](research-plan.md#baselines): the median and the median absolute deviation of a trailing window of every series, and an alert after three consecutive readings more than six scaled deviations away. The defaults are a window of 360 readings, 60 as the minimum, recovery after six normal readings, and a floor on the scale that depends on the unit, so a series that never moves does not turn a small change into an infinite score. Counters are judged by their rate, and a reset or a step backwards skips the reading. The domain of an alert comes from the metric name.

These numbers are starting values and they have not been tuned. The [first measurement](#first-measurement) ran them on ten faults of two kinds, which is development data, so no result from B1 is a claim yet. The plan freezes them in a commit after E0 and before a candidate method touches the sealed test split.

## First measurement

One campaign made with `scripts/lab-run.sh` on the development workstation: five runs of `cpu-burn`, five of `memory-cgroup` and three without a fault, 300 seconds each at a one second interval, which is 65 minutes of trace. The timelines are the ones the script wrote, with the two nearly full filesystems of the machine declared as known conditions. The agent ran with the models off, so its alerts come from the threshold, forecast and anomaly observers with the default rules, and those rules were not changed after the campaign. The traces stay outside the repository because they carry the host name.

Intervals are 95% bootstrap intervals over the 13 runs.

| | Agent alerts | Baseline B1 |
| --- | --- | --- |
| Faults detected | 10 of 10 | 10 of 10 |
| Alerts | 22 | 229 |
| Relevant, unattributed, spurious | 15, 4, 3 | 58, 117, 54 |
| Precision | 0.68 [0.36, 1.00] | 0.25 [0.17, 0.34] |
| False alarms per day | 133 [0, 498] | 2393 [1125, 4186] |
| Median delay | 10.0 s [3.0, 22.0] | 3.0 s [3.0, 3.0] |

The agent also had 26 alerts that matched the known conditions and were ignored. Paired by run, the agent minus B1 is -2260 false alarms per day [-3938, -1125] and +7.0 s of delay [0.0, 19.0]. Recall does not differ.

### What the runs show

- **One run holds every false alarm.** All 7 unattributed and spurious alerts of the agent come from `memory-cgroup-1`: alerts about disk latency, disk busy time and I/O pressure, three of them 98 s to 102 s before the onset and four inside the window of the fault, 9 s to 14 s after the onset. The other 12 runs, including the three without a fault, had no alert that their timelines do not admit. The protocol does not control the other work on the machine, and nothing here shows what caused those alerts. The four inside the window may be an effect of the fault, which the declared domain of a fault does not allow for.
- **CPU saturation is detected late.** The delay is 17.0 s to 23.9 s in the five `cpu-burn` runs and 3.0 s in each of the five `memory-cgroup` runs. The trace shows why. The rule `cpu.pressure` watches `pressure.some_avg10`, the average that the kernel keeps over a 10 second window. In the five runs that series first reached the warning threshold of 50% between 12 s and 19 s after the load began, and it peaked at 61% to 78%, so no rule that waits for it can be faster. The [kernel documentation](https://docs.kernel.org/accounting/psi.html) exports the cumulative stall time, `total` in microseconds, to detect spikes that the averages hide and "to average trends over custom time frames". The first campaign ran before the pressure collector read that counter.
- **All faults were detected, which is weak evidence.** A bootstrap over runs that had no miss cannot show one, so the recall interval is [1.00, 1.00]. If the ten faults are treated as independent trials, the one-sided 95% upper bound of the miss rate is still 26%.

### What this does not show

It is one host, two kinds of small synthetic fault, five runs of each and 32 minutes without a fault, so a rate per day is an extrapolation from half an hour and one event. The runs are development data: the sealed test split of the plan does not exist, and B1 is untuned. Nothing here concerns storage, network or process faults, other kernels, containers on a cloud host or models.

The collector now derives the stall of each interval from `total`, and the default `cpu.pressure` rule reads it. The [second measurement](#second-measurement) repeats the campaign with it. The numbers above are those of the kernel average.

## Second measurement

The campaign was repeated after the collector began to derive the stall of each interval from `total` and the default `cpu.pressure` rule began to read it. It is the same protocol on the same host: 13 runs of at least 300 seconds at a one second interval, five of `cpu-burn`, five of `memory-cgroup` and three without a fault, with the same two known conditions, the same scoring and the models off. The agent was a release build of the tree after the stall share change and the cgroup path work, and before the evidence windows. It differs from the build of the first campaign in the `cpu.pressure` rule, whose thresholds and hysteresis did not change, and in the commits made in between to the cgroup collector, which are not expected to change a default metric or rule. The build of the first campaign was not kept, so that cannot be checked. The traces stay outside the repository.

| | Agent, first campaign | Agent, second campaign | B1, second campaign |
| --- | --- | --- | --- |
| Faults detected | 10 of 10 | 10 of 10 | 10 of 10 |
| Alerts | 22 | 55 | 531 |
| Relevant, unattributed, spurious | 15, 4, 3 | 16, 19, 20 | 69, 315, 147 |
| Precision | 0.68 [0.36, 1.00] | 0.29 [0.19, 0.55] | 0.13 [0.08, 0.21] |
| False alarms per day | 133 [0, 498] | 886 [222, 2314] | 6513 [3057, 12111] |
| Median delay | 10.0 s [3.0, 22.0] | 4.5 s [3.0, 6.0] | 3.0 s [3.0, 3.0] |
| Delay of `cpu-burn` | 17.0 s to 23.9 s | 6.0 s to 6.6 s | not computed |
| Delay of `memory-cgroup` | 3.0 s | 3.0 s | not computed |

The agent also had 26 alerts that matched the known conditions and were ignored. Paired by run, the agent minus B1 is -5627 false alarms per day [-9846, -2714], 0.161 more precision [0.095, 0.368] and +1.5 s of delay [0.0, 3.0]. Recall does not differ.

### What the second campaign shows

- **CPU saturation is detected in about 6 s, where it took 17 s to 24 s.** In all five `cpu-burn` runs the first relevant alert is `cpu.pressure` on `pressure.some_stall_percent`, 6.0 s to 6.6 s after the onset. In the first campaign it was the same rule on `pressure.some_avg10`. The rule waits for six readings above 50%, and six readings take 6 s at a one second interval. The delay of `memory-cgroup` is the same 3.0 s. The median of 4.5 s mixes the two kinds of fault, so the two lines that follow it in the table say more.
- **The false alarms rose, and the rule that changed raised none of them.** The agent had 39 alerts that its timelines do not admit, against 7, and `cpu.pressure` is not among their rules. 25 of them come from two runs, each with a burst of memory pressure, reclaim stall, I/O pressure, disk latency and iowait findings within one minute. In `cpu-burn-5` there are 12, from 74 s to 44 s before the onset, so before the fault was injected. In `memory-cgroup-4` there are 13, from 19 s to 64 s after it. The `memory-cgroup` fault runs with swap off, so its own pages cannot cause swapping, and the host does swap. That fits other work on the machine, and the traces do not prove it. The other 14 are 6 TCP retransmit findings, which the first campaign did not have, 5 forecasts that the root filesystem will fill and 3 swap usage findings. The root filesystem was nearly full during every run, but the known conditions name `fs.used_percent` and `fs.inodes_used_percent` and not the forecast of `fs.avail_bytes`, so those 5 count against the agent although the condition was real.
- **The data do not say whether the detector got worse.** The intervals of the two campaigns overlap, from 222 to 498 false alarms per day and from 0.36 to 0.55 of precision. The code of B1 did not change and its alerts went from 229 to 531. B1 also reads the stall series that the trace now holds, so that rise shows only that the two campaigns were not made under the same conditions.

### What the second campaign does not show

It is the same host, the same two faults and five runs of each. The rule was changed after the first campaign showed the delay, so the ten faults of the first campaign were development data for that change. The second campaign checks it on fresh runs, and it is still not a test of it. The delay is a number of readings, six, so at the default interval of ten seconds it would be ten times as long as at the one second of these runs. The machine was in use during the runs, which makes the false alarm rate a property of the machine and the detector together. The protocol counts raised findings, and a disturbance that raises findings in memory, storage and CPU counts once for each.

Not done yet: repeat the campaign on a host with no other work, and count incidents and not findings.

## What is not built

- Scoring by incident, so that one disturbance counts once.
- The fault injection orchestrator and its catalog. The scripts inject four faults, and the timeline of any other fault is written by hand.
- B2, the seasonal baseline, and B3 to B7.
- The metrics of diagnosis, calibration, cost and stability.
- A report generator that joins runs, detectors and tables. `evaluate` prints one detector at a time.

## Keeping the two languages honest

The trace is written by Rust and read by Python. A golden file, `crates/agent/tests/fixtures/trace-v1.jsonl`, is produced by the Rust writer, and a Rust test fails when its bytes change. The Python tests read the same file. A change of the format therefore breaks both suites, and the fix is to bump the schema and regenerate the file with `SYSORA_UPDATE_GOLDEN=1`.
