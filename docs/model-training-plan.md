# Plan: training the first host models

> Implemented, with departures. The plan was carried out on 2026-12-16 and made the pack `sysora-trained`. [Its card](../models/sysora-trained/README.md) has the data, the selection, the results and the verdict: the three models pass the [success criterion](#success-criterion) below, and `nano-memory` alone also meets E6 of the research plan. The run departed from this page in these points:
>
> - The campaign ran in four Ubuntu 24.04 virtual machines on the development machine, not on the machine itself, which recorded only a 30-minute replay check of false alarms.
> - The campaign was 80 runs, 20 of each of the three faults and 20 without a fault, in place of the 55 runs of one night below. The four machines ran at the same time.
> - The splits are by machine and round, not chosen run by run: every run of the fourth machine is a test run.
> - The ladder used windows of 12 and 30 points, hidden layers up to 2048 × 1024 for `nano-cpu` and `nano-io`, and distillation from a forecasting model, which did not help ([distillation](training.md#distillation-from-a-forecasting-model)).
> - `nano-memory` reads `mem.used_percent` alone, was trained on copies of the runs shifted in level and scaled, with synthetic benign rises, and has thresholds chosen by hand from a sweep on the validation runs.
> - `sysora-ml train` gained floors under its thresholds.
>
> The rest of the page is the plan as it was written, and where it differs from the card, the card is right.

## Why a plan and not a bigger model

[A first run](training.md#a-first-run) showed that the pipeline works from a trace to a pack the agent loads, and that a CPU model is no better than a threshold. A pilot made after it, outside the repository, asked whether size helps. It trained models of 6 KB to 3 MB on a 27.4 hour trace of one server, recorded at the default interval of 10 seconds and cut into 16 runs, with `future-level` labels:

- **The last value beat every model.** For I/O pressure the last value ranked the test windows with an AUC of 0.998 and no model passed 0.54. For memory used above 60%, the last value scored 0.82 to 0.83 and the models 0.78 to 0.81.
- **Size did not help.** Every model stopped early, with its best epoch between 0 and 8, so the extra capacity was never used. A longer window helped more than a wider network, by 0.01 to 0.02 of AUC, which is inside the noise of 7 to 11 test events.
- **The label was too easy.** `future-level` asks whether a series will cross a level. Pressure and memory move smoothly, so the current value already answers it.
- **The data had no events to learn.** Memory never passed 70.5%, so a label at 90% had no positive window in 8,908. The out-of-memory kills of that server were cgroup limits inside one 10 second round, which no model of host series sees.

What is missing is data with real events at the interval the agent runs, and a measure of "better" that is the agent's own observers. This plan provides both.

**Verify.** The pilot ran on another workstation, with Python 3.12 and numpy 1.26, on one host and 2 to 11 events per split. Its traces stay out of the repository because they name the host, and its figures are development data, not results.

## What blocks training today

| Gap | Where | Effect |
| --- | --- | --- |
| The Lab records at 1 second only | `scripts/lab-run.sh` writes `interval = "1s"` | The agent enforces the `interval_ms` of a pack and runs at 10 seconds by default, so a pack trained on Lab runs does not load on a default agent |
| Lead, fault and tail are sized for 1 second | `lab-run.sh` defaults and the fixed 120, 90, 90 of `lab-campaign.sh` | At 10 seconds a window of 30 points is 300 seconds, so a lead of 120 seconds gives no ready window before the onset |
| No host memory or I/O fault | `lab-run.sh` injects `cpu-burn` and `memory-cgroup` | `memory-cgroup` presses one cgroup, domain `container`. Nothing makes a memory or storage event that a model of host series can learn |
| The campaign runs a fixed set of faults | `lab-campaign.sh` | Runs cannot be chosen per fault |
| `compare` pairs alerts only with a built-in baseline | `sysora-ml compare` in `ml/src/sysora_ml/cli.py` | The agent with a pack cannot be compared, paired by run, with the agent without it, which is the bar of [ADR 0006](adr/0006-ship-small-models-with-the-install.md) |
| `--domain` is not checked by the trainer | `sysora-ml train` | A domain such as `io` becomes `other` in the agent without a warning |
| The npm packages carry no models | `packages/npm/scripts/build.js` | Out of scope until a model passes |

## Decisions already made

- **Where.** The campaign records on the development laptop, not on a disposable virtual machine. That keeps the setup small and makes the [risks](#risks) below about other work on the machine apply.
- **Faults.** Two new faults may be injected on that machine: a host memory leak and I/O saturation, each bounded and reversible.
- **License.** The weights of any pack are under Apache-2.0, as the code.
- **Data.** The traces stay out of the repository. Whether they become a public dataset is decided after the results, and a published trace would have the host name and the identifiers removed first.

## The campaign

The agent records at its default interval of 10 seconds, with the models off, as the first two campaigns did. A trace recorded at 1 second is not resampled, because rates and the kernel's `*_avg10` averages mean something else at another pace.

| Phase | Seconds | Why |
| --- | --- | --- |
| Lead | 360 | A window of 30 points, 300 seconds, is ready before the onset, with a minute of margin |
| Fault | 300 | 30 rounds of the fault |
| Tail | 180 | The recovery and the tolerance after the end |

A run is 14 minutes. The faults:

| Fault | What it does | Domain | Runs |
| --- | --- | --- | --- |
| `memory-leak` (new) | A transient user service fills tmpfs in steady steps until host memory used has risen by a set share, holds, and frees it. The service has `MemorySwapMax=0`, a `MemoryMax` that caps it, and stops early when available memory falls below a floor | `memory` | 15 |
| `io-saturation` (new) | Direct, synchronous I/O on one file in the state directory, with a fixed size and a cap on the bytes written in a run, removed at the end | `storage` | 15 |
| `cpu-burn` | As today | `cpu` | 15 |
| `none` | Nothing | none | 10 |

`memory-cgroup` is left out because its domain is `container` and no host model trains on it. `cpu-burn` stays, both for a CPU model and as negatives for the other two: a memory or storage model must stay quiet while the CPU is saturated.

That is 55 runs and about 13 hours, run in one night with the laptop on mains power, its sleep inhibited and nothing else in use. A second night of the same size is added only if the first gives a model that comes close to the criterion and needs more test runs.

## Training

- **Label.** `faults`, with `--fault-domain` set to the model's domain. It labels the state of a fault, so it measures detection and not prediction. The case where a model can add something is the leak: memory that grows steadily while it is still far below the 90% of the default rule.
- **Inputs.** Only series of the host, which carry over to another host: `mem.*`, `swap.*`, `vm.*`, `pressure.*`, `cpu.*` and `load.*`. Series of one container or one disk device carry an identifier and are left out.
- **Models.** `nano-memory` (domain `memory`), `nano-io` (`storage`) and `nano-cpu` (`cpu`).
- **Ladder.** Hidden layers `32,16`, `64,32` and `128,64`, windows of 30 and 90 points, seeds 0, 1 and 2: 18 trainings per model. A larger network is tried only if the training split is also poor, which is underfitting. If training is good and validation is poor, the answer is more data and not more parameters.
- **Splits.** By run, chosen by hand before the first training and written down: for each fault 5 runs train, 5 validate and 5 test, and of the fault-free runs 4, 3 and 3. The test runs are scored once per candidate and are not used to choose anything.

## Success criterion

A model goes into a pack only if it beats the agent's own observers, which is baseline B0 of the [research plan](research-plan.md#baselines), on the test runs:

1. Every test run is replayed with `sysora replay --format json` twice, without the pack and with it.
2. Both alert files are scored with `sysora-ml evaluate` against the run's timeline, and the two detectors are compared paired by run, which needs the extension of `compare` listed under the work items.
3. The model passes when, on its fault and with at least 5 test runs, it has a shorter median delay with recall and false alarms per day no worse, or fewer false alarms per day with the same recall, and the 95% bootstrap interval of the difference excludes zero.

The report's AUC margin over the last value and the trend stays a first filter, not the bar.

A model that passes is also replayed over a few hours of ordinary use of the laptop, recorded at 10 seconds with a timeline that holds only a tolerance, to count its false alarms on a busy host. The 27.4 hour trace of the pilot can serve the same purpose if it is copied to this machine, as a replay only: training a shipped pack on it would put the statistics of a production server in the manifest.

## What changed in the runtime since this plan

The agent now runs a GRU, a causal TCN and an autoencoder next to the perceptron, reads a versioned feature specification, accepts schema 2 packs with named, calibrated outputs, and can run a model in shadow mode ([features.md](features.md), [ADR 0037](adr/0037-feature-spec-pack-v2-and-shadow-mode.md), [ADR 0038](adr/0038-inference-runtime-and-compact-architectures.md)). The campaign and the success criterion above do not change: the first trained models are still perceptrons, and a model that passes could be run in shadow mode on a host before it alerts. Training a recurrent or convolutional model, the encoder and the per-host adaptation are not built.

## Work items

Each item is a small pull request, in this order, and nothing after item 1 starts before this plan is approved.

1. This plan.
2. `lab-run.sh` takes the interval, and the lead, fault and tail scale with it. `lab-campaign.sh` takes the list of faults and the runs of each, and its fixed phases become arguments. [Evaluating a detector](evaluation.md#making-a-run) follows.
3. The faults `memory-leak` and `io-saturation` in `lab-run.sh`, with their timelines and documentation.
4. `sysora-ml train` refuses a `--domain` that the agent does not know. `sysora-ml compare` accepts two alert files per run, so two configurations of the agent are compared paired by run.
5. The campaign. No change to the repository: the traces go to a directory outside it, with the commit of the binary that recorded them.
6. Training and evaluation. The result goes into [Training a model](training.md) as a second run, whatever it is.
7. Only if a model passes: an ADR for how the npm packages carry the pack, its digests and its size.

## Environment

The laptop has a Linux 7.0 kernel with cgroup v2 and pressure information, 16 cores and 30 GB of memory. Building and training need a Rust toolchain of version 1.88 or newer, installed with rustup in the home directory, `uv` for the `ml/` environment with `uv sync --extra train`, and `fio` for the I/O fault if the fault uses it. The campaign runs a release build of one commit, and the run directories record which.

## Risks

- **Other work on the machine.** The first two campaigns found false alarms that fit other work on the host. A laptop in use would make the negatives a property of its owner. The campaign runs overnight with nothing else open, and known conditions go in `SYSORA_LAB_CONDITIONS`.
- **Sleep and heat.** A laptop that suspends breaks a run, and one that throttles changes the CPU signal. Sleep is inhibited for the campaign and the machine stays on mains power.
- **Wear of the disk.** Saturating an NVMe drive for 300 seconds can write hundreds of gigabytes. The I/O fault favors reads of a file written once and small synchronous writes, and caps the bytes written in a run, so the campaign writes a stated amount that is reported.
- **A leak that hurts the desktop.** The memory fault is capped by its service limit, uses no swap, and stops when available memory falls below its floor.
- **One host.** Every model will have seen one machine, and the normalization in its manifest is that machine's. The report warns about this, and the documents will not claim that a model carries over to other hosts until runs from another host say so.
- **Development data.** These runs are not the sealed test split of the research plan, whose workloads do not exist yet. A model that passes here is a candidate, and the research plan's experiments still apply to it.

## Decisions left to the owner

These come up in the work and are proposed, not implemented, by this plan: a model over a pattern of series or an aggregate such as the worst container, which the loader does not support and which matches the real failures of the pilot server; a sparse trace format, since most values do not change from one round to the next; and how the npm packages carry models.

**Verify.** This plan was written from the code and documents of commit `c4440a2`. Nothing in it was run on the laptop, and the duration, the bytes written by the I/O fault and the size of the memory fault are estimates until item 2 and item 3 measure them.
