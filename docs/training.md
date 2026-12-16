# Training a model

`sysora-ml train` turns recorded runs into a model pack and a report. It is the training half of the path that [Observers](observers.md#how-a-model-is-trained-and-exported) describes. The [recorder](recording.md) provides the data, this page says how a model is made from it, and [evaluating a detector](evaluation.md) judges a detector on runs it has not seen. The code lives in `ml/src/sysora_ml/training/` and its one dependency is numpy.

No dataset is published. The pipeline is tested on synthetic runs, and [A first run](#a-first-run) used it once on recordings from one host, where it showed that the pipeline works from a trace to a pack the agent loads and that a CPU model was no better than a threshold. [A second run](#a-second-run), on 80 runs recorded at the default interval of ten seconds in four Lab virtual machines, trained the pack that ships, `sysora-trained`, and [its card](../models/sysora-trained/README.md) gives the data, the selection and the results, with Lab evidence only. The report is built so that it says so when a model does not beat a simple baseline, and only a replay against the default rules, in [evaluating a detector](evaluation.md), shows whether a model finds anything that the statistical observers miss.

## What you need

| Need | Detail |
| --- | --- |
| Runs | Directories that each hold a `trace.jsonl` and, for the `faults` label, a `timeline.toml`. [Recording and replay](recording.md) makes the trace, and [what a run is](evaluation.md#what-a-run-is) describes the timeline. Every run must have the same interval. |
| numpy | `uv sync --extra train` in `ml/`, or any environment where `import numpy` works. Without it the command prints how to install it and exits with 2. The other `sysora-ml` commands do not need it. |
| A license | `--license` has no default. The person who trains a model states the terms of its weights. |

```console
$ cd ml
$ uv sync --extra train
$ uv run sysora-ml train --runs runs --out model \
    --id nano-memory --domain memory --license Apache-2.0 \
    --feature mem.used_percent \
    --feature 'pressure.some_avg10{resource="memory"}' \
    --window 30 \
    --label future-level --target mem.used_percent --level 90 --horizon 60s
```

`--runs` names a directory whose subdirectories are the runs, and it can be given more than once. `--out` receives `pack/`, which `sysora models install` accepts, and `report.json`. An error in the input is one line on standard error and exit status 2. A missing file, an unknown run, a conflicting option and a feature that never varies are all of that kind.

| Flag | Default | Meaning |
| --- | --- | --- |
| `--runs DIR` | required | A directory of runs. Repeatable. |
| `--out DIR` | required | Receives `DIR/pack` and `DIR/report.json`. |
| `--id`, `--domain`, `--license` | required | The model id, the domain of the findings it raises, and the license of the weights. The domain is one of those of the agent: `memory`, `cpu`, `storage`, `network`, `kernel`, `container`, `agent` or `other`. |
| `--tier` | `nano` | The tier written in the manifest. |
| `--pack-name`, `--pack-version` | the `--id`, `0.1.0` | The name and the version of the pack in its manifest, which `sysora models list` prints. |
| `--feature SERIES` | required | An input series, such as `mem.used_percent` or `pressure.some_avg10{resource="memory"}`. Repeatable. The first one is the one the baselines look at. |
| `--window N` | 30 | Points of each series that the model sees. |
| `--label` | required | `future-level` or `faults`. See [Labels](#labels). |
| `--target`, `--level`, `--horizon` | | The series, the level and the time ahead of `future-level`, such as `60s` or `5m`. |
| `--below` | off | `future-level` looks for a fall to the level and not a rise to it. |
| `--include-in-breach` | off | `future-level` keeps the windows that are already past the level. |
| `--fault-domain DOMAIN` | the model domain | A domain of the timeline whose faults count for `faults`. Repeatable. |
| `--validation-run NAME`, `--test-run NAME` | a seeded draw | Choose the runs of those splits. Repeatable. |
| `--seed` | 0 | Seeds the split and the training. |
| `--hidden` | `16` | The hidden layers, such as `16` or `32,16`. |
| `--activation` | `relu` | `relu` or `tanh`. |
| `--learning-rate`, `--weight-decay`, `--batch-size`, `--max-epochs`, `--patience` | `0.001`, `0.0001`, 64, 300, 20 | The optimizer. |
| `--warning-rate`, `--critical-rate` | `0.01`, `0.001` | The share of validation windows that are not positive which may reach each threshold. |
| `--warning-floor`, `--critical-floor` | `0.5`, `0.9` | The lowest each threshold may be, whatever the rates give. |
| `--baseline-feature` | 0 | The position of the feature that the baselines use. |

## Windows

A model sees the last `window` points of each feature, oldest first, one feature after the other. The trainer replays the trace with the rules of the agent's model observer, so a training window is one that the agent could have built.

- A feature is ready after `window` points since its last interruption, such as a counter reset, and since the last step back of the clock by more than a second. A smaller step back is dropped.
- The newest point must be no older than one and a half intervals. A round without a fresh value for every feature gives no window.
- Values that are not finite are dropped.
- The agent keeps 360 points of each series by default, so a window cannot be longer than that. The trainer refuses a longer one, because the model could never run.

A contract test keeps this replay the agent's. `ml/tests/fixtures/windows/cases.json` lists by hand a set of small cases: the readings and the interruptions of each round, and the input that the model must get, or none. The trainer replays the file in `ml/tests/test_windows_contract.py`, and `crates/agent/tests/windows_contract.rs` replays it through the agent's own replay path with a model that records what it is given. Both must produce the listed inputs to within `1e-6`, and both check the limits above, 360 points and one second, against the ones recorded in the file. A change to how the agent builds a window fails one side until the other follows.

Each feature is normalized with its mean and its standard deviation over the points of the labeled windows of the training runs, and the value is clipped to ±10, which is what the agent does. A feature that does not vary in the training windows is refused, because nothing can be normalized by a zero spread.

A series is known by its name and its exact labels. A series of one container carries the cgroup path of that container, so a model trained on it fits that container, and a path that embeds an identifier fits only the run that recorded it. Models over series of the host, such as `mem.*`, `cpu.*` and `pressure.*`, carry over to other hosts. A model cannot yet take a series by pattern or an aggregate over many entities.

## Labels

Every window gets a label that is positive, negative or none. A window with no label is left out of training and of every figure, and the report counts it as unlabeled for each run.

### `future-level`

The label is computed from the trace itself and needs no timeline. A window is positive when the target series reaches the level within the horizon after the window. It is negative when no round within the horizon reaches it and every round in the horizon has a value. The target does not have to be one of the features.

A window has no label in three cases. The target has no value at the last round of the window or is already past the level, unless `--include-in-breach` is given, because predicting a state that already holds says nothing. The trace ends before the horizon does. A round in the horizon has no value for the target and none of the others reaches the level.

The rule asks "will this reach that level soon?". It does not ask whether the level means trouble, which is for whoever sets it. A model that learns it from the target's own trend is a forecast, and the [baselines](#the-report) say whether a trend alone already does as well.

### `faults`

The label comes from the fault timeline of each run. A window is positive from the onset of a fault of the chosen domains to its end. It is negative outside every fault and outside the tolerance margins before and after a fault. A window inside a margin has no label, because it is not clear which side it belongs to. A run without a timeline is an error.

This labels the state of the fault, which is detection and not prediction. A window already inside the fault is positive however it looks, so a model can score well by recognizing the fault in progress.

## Distillation from a forecasting model

A pretrained forecasting model cannot run in the agent, which runs only multilayer perceptrons. It can still teach one. `sysora-ml teach` replays each run, asks the model to forecast every point of every feature from the points before it, and writes `teacher.json` next to the trace: for each round, how far the actual value fell from the forecast median, in units of the spread between the 10% and 90% quantiles, the worst over the features. A point that the model did not expect scores high.

```console
$ cd ml
$ uv sync --extra teacher
$ uv run sysora-ml teach --runs runs --feature mem.used_percent \
    --feature 'pressure.some_stall_percent{resource="memory"}' --context 64
$ uv run sysora-ml train --runs runs ... --teacher-weight 0.3
```

`--name` writes another file than `teacher.json`, so that each model of a pack can learn from a teacher of its own features, and `train --teacher-file` reads it. The default model is `amazon/chronos-bolt-tiny` at the revision pinned in [third-party models](third-party-models.md#pinned-revisions), under Apache-2.0, and `--model` and `--revision` choose another. The extra `teacher` installs torch and `chronos-forecasting`, which the agent never loads. `--context` is the most history a forecast sees: a round gets a score once its feature has two points without an interruption, and the context grows from there up to that length.

`--teacher-weight` is the share of the loss that follows the teacher. Each training window gets the target `s² / (s² + 9)` of its score `s`, so a surprise of three spreads is 0.5, and the cross-entropy against that target is mixed with the class-weighted cross-entropy against the label. Because the cross-entropy is linear in its target, the mix is one target and one weight per window, and the network and its file do not change. Early stopping and the thresholds still use only the labels of the validation runs, so the teacher can change what the model learns and not how it is judged. With a teacher weight, every training window needs a score, and the command names the runs that lack one. The report and the `source` of the manifest record the teacher, its revision, its context and the weight.

The teacher sees one series at a time and knows nothing of faults, so a model that follows it alone is an anomaly detector and not a detector of a fault. Whether the mix helps is a measurement, made like any other on test runs and against the agent.

## Splits

Runs are split, never windows. Neighboring windows overlap almost completely, so a split by window would put near copies of the same moment in training and in test.

- `--validation-run` and `--test-run` choose the runs. Everything else trains.
- Without them, a seeded draw splits runs with events and runs without them separately, so that each split sees both. A group of fewer than three runs is not split, and a split that gets no run is refused.
- Each split must hold at least one positive and one negative window, or the command stops and names the split.

Training fits the weights on the training runs. Early stopping and the thresholds use the validation runs. The test runs are scored once and are used for nothing else.

## The model

The model is a multilayer perceptron of the kind the agent runs: dense layers with `relu` or `tanh` hidden units and one output with a sigmoid, between 0 and 1. It is trained with the cross-entropy of the output against the label, weighted so that the two classes count the same, because incidents are rare windows. An L2 penalty acts on the weights, the optimizer is Adam on shuffled minibatches, and training stops when the validation loss has not improved for `--patience` epochs. It keeps the weights of the best epoch. The seed fixes the initial weights and the shuffling, so the same data and options give the same pack.

The weights are rounded to `f32` before anything is measured, because that is the precision of the file and of the agent. The figures in the report are those of the rounded model.

The score is a ranking of windows. It is not a probability, and it is not calibrated: the class weights alone would move it. The agent compares it with the two thresholds and publishes it as the `model.score` series, and nowhere does it call it a probability.

## Thresholds

The warning and critical thresholds come from the scores that the trained model gives to the validation windows that are not positive. A threshold is the lowest score, rounded up to six decimals, that at most `floor(rate × N)` of those `N` windows reach. `--warning-rate` and `--critical-rate` set the rates, 1% and 0.1% by default, and the critical threshold is never below the warning threshold. A threshold is also never below its floor, `--warning-floor` and `--critical-floor`, 0.5 and 0.9 by default. The class weights make the loss balanced, so 0.5 is the score where the network leans to neither class. When a model separates the validation windows almost perfectly, the windows that are not positive score near zero, the rates put the thresholds inside that noise, and a new run or a new host crosses them for no reason; the floor keeps a threshold where the network has to lean to a fault.

This turns a tolerance for false windows into a number. It does not turn it into a false alarm rate for the agent, because the agent raises a finding only after consecutive rounds. The [report](#the-report) replays that rule to estimate the false alarms per hour. The validation runs also decide when training stops, so their figures flatter the model, and the test split is the one to read.

## The report

`report.json` and the table that the command prints hold, for the training, validation and test splits:

| Figure | Meaning |
| --- | --- |
| AUC and average precision | How well the scores rank the positive windows above the others. Not available when a split has windows of only one class. |
| Recall, false positive rate and precision, at the warning and the critical threshold | Counts of windows, in a confusion matrix. |
| False episodes per hour | The hysteresis of the agent applied to the scores of each run in order: an alarm starts after two consecutive windows at or above the warning threshold and ends after three below it. An episode with no positive window is false, and the count is divided by the hours of windows that are not positive. |
| Events detected | An event is an unbroken stretch of positive windows. It is detected when an alarm episode overlaps it. |
| Delay | The time from the first positive window of a detected event to the start of the alarm, in seconds, as a median. Zero means that the alarm was already up. |

Two baselines that need no training are scored on the same windows: the last value of the baseline feature, and its trend extended over one window. Whether a high value or a low one counts as trouble is decided on the training split, so a baseline is not penalized for pointing the wrong way. They are a first bar. A model that does not beat the better of them by 0.01 of AUC on the test split should not ship, and the margin is a rule of thumb of this tool. The real bar of [ADR 0006](adr/0006-ship-small-models-with-the-install.md) is the statistical observers of the agent, which this report does not run. To measure against it, replay the test runs with the pack and without it, and give both alert files of each run to [`sysora-ml compare`](evaluation.md#comparing-two-detectors).

`n/a` marks a figure that cannot be computed on that split, and it is `null` in the JSON. It is never zero. The JSON also records the libraries used, the options, the label rule, and for every run its split and its counts of rounds, ready windows, unlabeled, positive and negative windows. It names no host: it records only how many hosts the traces came from, when they say.

The command adds a warning in these cases:

- always, that the model is only valid at the interval of its training data, which the manifest records and the agent enforces;
- the traces come from fewer than five hosts, when they name their host;
- the validation or the test split has fewer than five runs, which is too few for an interval on any figure;
- the validation or the test split has fewer than five events, so the detection rate rests on very few cases;
- the model does not beat the better baseline on the test split by 0.01 of AUC.

## What the pipeline does not show

- **A different pace is refused, not adapted.** A model trained at one second sees a different signal at ten. The pack records `interval_ms` and the agent rejects the model when `agent.interval` is another number of milliseconds, so a pack trained on one second lab traces does not load on an agent that samples every ten seconds. Nothing resamples the data: to use a model at another interval, record traces at that interval and train again. An agent built before the key existed ignores it and loads the model.
- **Behavior in the agent.** The model is trained in `f64` and stored in `f32`, and the agent computes in `f32`. A contract test makes the Rust loader and the Python side agree within `1e-5` on a fixed pack. How the windows are built has its own contract test, described under [Windows](#windows). Neither test runs on each trained pack. To check one, replay a held-out trace through the agent with the pack installed, as in [A first run](#a-first-run), and compare.
- **The alarm replay is an estimate.** It applies the hysteresis of the agent and nothing else. It leaves out the other observers, the rules and the grouping of findings into incidents.
- **Few runs and one host.** A split of a few runs gives figures without an interval, and one host says nothing about another. `sysora-ml evaluate` computes bootstrap intervals for a detector over runs, and the training report does not.
- **Injected faults.** The Lab scripts inject four faults: a saturated CPU, a memory limit on a cgroup, a memory leak and a saturated disk. A model trained on them recognizes those, and nothing here says how it behaves on a real leak, a noisy neighbor or a failing disk.
- **No comparison with the statistical observers of the agent.** The baselines of the report are a threshold and a trend on one series. The [experiment E0](research-plan.md#e0-recorder-replay-and-baselines) baselines run the agent's own detectors, and a model has to beat those before it ships.

## A first run

The 13 runs of a lab campaign were used: 5 with a CPU saturation of 90 seconds, 5 with a memory limit on a cgroup and 3 without a fault. They were recorded at one second on one workstation that was in use, with the [lab scripts](evaluation.md#running-a-campaign), and each has 301 to 304 rounds. The label is the CPU fault, so the only positive windows are in the 5 saturation runs.

```console
$ sysora-ml train --runs runs --out model \
    --id nano-cpu-lab --domain cpu --license Apache-2.0 \
    --feature cpu.usage_percent \
    --feature 'pressure.some_avg10{resource="cpu"}' \
    --window 15 --label faults --hidden 8 --seed 1
```

```text
model nano-cpu-lab  domain cpu  window 15 x 2 features at 1 s  257 parameters
label: a fault of cpu is active, from its onset to its end
trained 300 epochs, best 292
thresholds: warning 0.039708, critical 0.289702

split       runs  windows positive     AUC      AP  recall  false/h  events  delay s
train          7     1690      270   1.000   1.000   1.000     0.00     3/3      1.0
validation     3      759       90   1.000   1.000   1.000     5.38     1/1      1.0
test           3      759       90   1.000   1.000   1.000    21.52     1/1      1.0
baseline on test, last value: AUC 1.000
baseline on test, trend extended over one window: AUC 0.995
```

The seven warnings of the report followed: one host, splits of three runs, one event in each of validation and test, the interval, and that the model does not beat the better baseline. What the run shows:

- **The chain works.** The trace became a pack of 1.2 KiB that `sysora models verify` accepted and `sysora models list` loaded.
- **The agent and the trainer agree.** Each of the 13 runs was replayed through `sysora replay` with the pack installed, and the rounds at which the model's finding was raised and cleared were compared with the alarm rule of the report applied to scores computed in Python from the weights in the pack. All 13 runs gave the same rounds, among them runs with no alarm and a run with four episodes. On the held-out run `cpu-burn-4`, the three scores that the agent published differ from the Python scores by less than 4e-8. The comparison was made by hand with scripts that are not in the repository. It checks that two implementations agree, on runs that include the training runs, and says nothing about how well the model generalizes.
- **The model is no better than a threshold.** The last CPU value alone ranks the test windows with an AUC of 1.000, as the model does. A saturated CPU is easy to see, so this pack is a demonstration of the pipeline and not a candidate to ship.
- **The thresholds did not transfer.** They come from three validation runs in which the CPU was quiet, so the warning threshold is 0.04. On the test split the replay counts 21.5 false episodes an hour, four episodes in 0.19 hours of windows that are not positive, all in `memory-cgroup-1`, a run where the host CPU reached 75% with no CPU fault injected. A 1% rate of validation windows is not a rate of false alarms on a host that is busy for other reasons, and splits of three runs cannot say more than that.

## A second run

The [training plan](model-training-plan.md) was carried out on 2026-12-16 and made the pack that ships, `sysora-trained`. [Its card](../models/sysora-trained/README.md) has the data, the results and the verdict. This section is the procedure, with the commands that remake the three weight files.

**The runs.** 80 runs were recorded at 10 seconds in four multipass virtual machines, two with 2 cores and 4 GiB and two with 4 cores and 6 GiB, by the script that became [`scripts/lab-vms.sh`](evaluation.md#in-four-virtual-machines). In each of the 4 slots of a round every machine runs a different fault of `memory-leak`, `io-saturation`, `cpu-burn` and `none`, so only one machine at a time saturates the shared disk, and 5 rounds make 20 runs per machine:

```console
$ cargo build --release --locked -p sysora-cli --target x86_64-unknown-linux-musl
$ scripts/lab-vms.sh target/x86_64-unknown-linux-musl/release/sysora runs 5
```

A run is named after its machine, its fault and its round, such as `sysora-lab-2-memory-leak-4`. The split is by machine and round: every run of machine 4 is a test run, rounds 4 and 5 of machines 1 to 3 are validation runs, and the rest train. Each validation and test run is named on the command line with `--validation-run` and `--test-run`; `SPLIT` below stands for those 44 options.

**`nano-cpu` and `nano-io`** train on the recorded runs:

```console
$ sysora-ml train --runs runs --out cpu --id nano-cpu --domain cpu --license Apache-2.0 \
    --pack-name sysora-trained \
    --feature cpu.usage_percent --feature cpu.user_percent --feature cpu.system_percent \
    --feature load.per_core_1m --feature 'pressure.some_stall_percent{resource="cpu"}' \
    --label faults --window 30 --hidden 32,16 --seed 0 --max-epochs 200 --patience 15 SPLIT
$ sysora-ml train --runs runs --out io --id nano-io --domain storage --license Apache-2.0 \
    --pack-name sysora-trained \
    --feature 'pressure.some_stall_percent{resource="io"}' \
    --feature 'pressure.full_stall_percent{resource="io"}' \
    --feature cpu.iowait_percent --feature cpu.procs_blocked \
    --label faults --window 12 --hidden 32,16 --seed 0 --max-epochs 200 --patience 15 SPLIT
```

**`nano-memory`** trains on copies of the runs. The recorded leaks all start from 5 to 15% of memory in use, and nothing in the runs makes memory grow for a benign reason, so a model trained on them alone learned a rise from a low level. `sysora-ml augment` writes, for each run, 9 copies with the rise of `mem.used_percent` scaled by 1, 0.5 or 0.25 around its baseline and the whole series shifted by an amount drawn from the name of the copy, and, for each run without a memory fault, 8 more copies with a step or a 60-second ramp of 5 or 12 points added at a random time. It keeps `mem.available_bytes` consistent with the new values, copies every other line of the trace unchanged, and skips a copy that would pass 98%. A copy keeps the round of its run at the end of its name, so the split above still applies, with `SPLIT` naming the copies of the validation and test runs:

```console
$ sysora-ml augment --runs runs --out runs-augmented
wrote 1200 runs to runs-augmented, skipped 0 that would pass 98%
$ sysora-ml train --runs runs-augmented --out memory --id nano-memory --domain memory \
    --license Apache-2.0 --pack-name sysora-trained --feature mem.used_percent \
    --label faults --window 12 \
    --hidden 128,64 --seed 2 --max-epochs 200 --patience 15 \
    --warning-floor 0.99 --critical-floor 0.995 SPLIT
```

**How the configurations were chosen.** For `nano-cpu` and `nano-io`, every combination of hidden layers of 32 × 16, 128 × 64, 512 × 256 and 2048 × 1024, windows of 12 and 30, teacher weights of 0 and 0.3 ([distillation](#distillation-from-a-forecasting-model)) and seeds 0, 1 and 2 was trained, 48 trainings each; for `nano-memory`, the first three sizes and both windows without a teacher, 18 trainings. The configuration with the highest validation AUC averaged over its seeds, rounded to three decimals, won, the one with fewer parameters and then the one without a teacher on a tie, and then its seed with the highest validation AUC, the lowest seed on a tie. Every validation AUC was between 0.990 and 1.000. For `nano-cpu`, seven configurations with a window of 30 tied at 0.999 and 32 × 16 without a teacher won. For `nano-io`, every training reached 1.000 and 32 × 16 with a window of 12 won. For `nano-memory`, 128 × 64 with a window of 12 averaged 0.9935 and 32 × 16 0.9934, which the rounding made 0.994 and 0.993. A teacher weight of 0.3 raised the average of some configurations, such as `nano-cpu` with 512 × 256 and a window of 12, but never above the best configuration without one, so the chosen models use no teacher and the commands above need neither `sysora-ml teach` nor its dependencies.

**The thresholds of `nano-memory`.** The rates of `sysora-ml train` put them inside the noise of the negative windows, so they were chosen on the validation copies with `sysora-ml sweep`, which scores the runs with a model of a pack and applies the alarm rule of the agent at each threshold:

```console
$ sysora-ml sweep --pack memory/pack --model nano-memory --runs runs-augmented VALIDATION
```

```text
model nano-memory  window 12  360 runs  25884 windows  1638 positive
alarm rule: raised after 2 windows at or above the threshold, cleared after 3 below

threshold     events  median delay s  episodes  false  false/h
     0.97      54/54              50        69     15     0.22
     0.98      54/54              70        60      6     0.09
     0.99      54/54              80        55      1     0.01
    0.995      52/54              90        53      0     0.00
    0.998      36/54             100        36      0     0.00
```

`VALIDATION` stands for a `--run` option for each validation copy, and the table shows five of the ten default thresholds. 0.99 is the highest threshold that found every validation leak, and 0.995 the lowest with no false episode. `--warning-floor 0.99 --critical-floor 0.995` above gives the model those thresholds, because its own cutoffs fall below them. `nano-cpu` and `nano-io` keep the default floors, 0.5 and 0.9.

The delay of the sweep is counted as in [the report](#the-report), from the first positive window, which comes up to one interval after the onset of the fault. Replayed through the agent with the pack installed, the same validation copies give 54 of 54 leaks found after a median of 90 s from the onset, and 1 of the 306 copies without a leak flagged.

**The pack.** The three packs became one: the header of the first manifest, which `--pack-name` names `sysora-trained`, then the `[[model]]` table of each, in the order memory, CPU, I/O, with the weight files next to it and a `NOTICE`. The `source` of `nano-memory` was then rewritten by hand to say that its 1,200 runs are copies of the 80, which is the only part of the manifest that the commands above do not write.

**Verify.** On 2026-12-16 the commands above, run on the 80 recorded runs with the code of this repository, wrote weight files with the digests in the manifest of `sysora-trained`: `187f7120…` for `nano-memory`, `f4cd290d…` for `nano-cpu` and `ad881804…` for `nano-io`, and the same normalization and thresholds. `sysora-ml augment` wrote the same 1,200 copies, tick for tick, as the script that made the training data. The runs are not published, because their traces carry the identity of the machines that recorded them, so only the holder of the runs can repeat this check; a new campaign gives new runs and new weights.

## After training

```console
$ python -m sysora_ml verify model/pack
$ sysora models install model/pack
```

`sysora models install` verifies the pack again, copies it to `models.dir` and prints which models load within the memory budget. Then restart the agent, as [Installing a model pack](deployment.md#installing-a-model-pack) describes.

To see what the agent will do with a pack before it runs live, replay a held-out trace through it and read the findings of the model observer:

```console
$ cat replay.toml
[models]
enabled = true
dir = "model/pack"
$ sysora replay runs/cpu-burn-4/trace.jsonl --config replay.toml --format json | grep '"observer":"model"'
```

Keep the report with the pack. A pack that you train is yours to license and publish. The only weights in the repository are those of `sysora-trained`, in `models/`.
