# sysora-trained

Status: **Implemented** as a pack; **Lab evidence only**. On a held-out Lab host, `nano-memory` finds memory leaks that the default rules miss, and `nano-cpu` and `nano-io` find the same faults as the rules, sooner. Nothing here shows that they carry over to production hosts, whose workloads the Lab does not have.

| Model | Domain | Fault it learned | Features | Window | Hidden layers | Parameters | File |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `nano-memory` | memory | used memory that keeps growing | `mem.used_percent` | 12 × 10 s | 128, 64 | 9,985 | 40 KB |
| `nano-cpu` | cpu | every core busy | `cpu.usage_percent`, `cpu.user_percent`, `cpu.system_percent`, `load.per_core_1m`, `pressure.some_stall_percent{resource="cpu"}` | 30 × 10 s | 32, 16 | 5,377 | 22 KB |
| `nano-io` | storage | the disk saturated by direct reads and synchronous writes | `pressure.some_stall_percent{resource="io"}`, `pressure.full_stall_percent{resource="io"}`, `cpu.iowait_percent`, `cpu.procs_blocked` | 12 × 10 s | 32, 16 | 2,113 | 9 KB |

Each model is a multilayer perceptron with a sigmoid output. Each one needs an agent sampling at 10 s, the default. The thresholds are in `manifest.toml`: 0.99 and 0.995 for `nano-memory`, 0.5 and 0.9 for the other two.

## Data

The Lab ([making a run](../../docs/evaluation.md#making-a-run)) ran in four Ubuntu 24.04 virtual machines on one workstation: two with 2 cores and 4 GiB, two with 4 cores and 6 GiB, kernel 6.8, pressure information on, no swap. Each VM recorded 20 runs at 10 s: 5 of each fault (`memory-leak`, `cpu-burn`, `io-saturation`) and 5 without one, 80 runs in all. A run is 6 minutes of baseline, 5 of fault and 3 of recovery. The VMs took turns so that only one at a time saturated the shared disk.

| Split | Runs | Which |
| --- | --- | --- |
| train | 36 | VMs 1 to 3, rounds 1 to 3 |
| validation | 24 | VMs 1 to 3, rounds 4 and 5 |
| test | 20 | VM 4, every round |

A window is positive while a fault of the model's domain is active, from its onset to its end; the runs of the other faults are negatives for it.

### Augmented runs for `nano-memory`

The recorded leaks all start from 5 to 15% of memory in use and grow by 40 points in 5 minutes, and nothing in the recorded runs makes memory grow for a benign reason. A model trained on them alone learned a rise from a low level: it missed a leak that started above about 40% in use, and it flagged a single step of 5 points as a leak. `nano-memory` was trained instead on 1,200 runs derived from the 80, which keep the split of the run they come from:

- Each run in 9 copies, with its rise scaled by 1, 0.5 or 0.25 around its baseline and the whole series shifted by an amount drawn uniformly between zero and what keeps it at or below 98%.
- Each run without a memory fault in 8 more copies, with a benign rise added at a random time and kept to the end: a step or a 60-second ramp of 5 or 12 points, shifted the same way.

`mem.available_bytes` is rewritten to match, so that the default rules see a consistent trace. Memory pressure, reclaim stalls and swap stayed at zero in every recorded run, since the leak never reaches pressure, and major page faults were almost always zero, so a single burst on a real host saturated the normalized input; `nano-memory` uses none of them.

## Training and selection

`sysora-ml train` fitted every model with early stopping on the validation runs:

- `nano-cpu` and `nano-io`: four sizes (hidden layers of 32 × 16 up to 2048 × 1024, the largest 2.4 million parameters or about 9.6 MB), windows of 12 and 30, teacher weights of 0 and 0.3, three seeds, 48 models each. The teacher was `amazon/chronos-bolt-tiny` ([distillation](../../docs/training.md#distillation-from-a-forecasting-model)) with a context of 24 rounds over the features of each model.
- `nano-memory`: three sizes up to 512 × 256, windows of 12 and 30, no teacher, three seeds, 18 models.

Each configuration was ranked by its mean validation AUC over the three seeds, rounded to three decimals, with ties going to the fewer parameters, and the seed with the best validation AUC was kept. Every configuration reached a validation AUC of 0.99 or more. The largest networks and the teacher did not improve on the small ones, so the selection kept small networks without a teacher.

The thresholds of `nano-cpu` and `nano-io` are the floors of `--warning-floor` and `--critical-floor`, 0.5 and 0.9. Without them the rates put the thresholds inside the scores of the windows without a fault, between 0.003 and 0.04, and the replays of the validation and test runs raised false alarms that the floors removed. The thresholds of `nano-memory` were chosen on the augmented validation runs with the agent's rule of two windows in a row: the warning is the lowest score that raised a finding in at most 1% of the 306 runs without a leak, 0.99, and the critical the lowest that raised none, 0.995. At 0.99 every one of the 54 validation leaks was found, after a median of 90 s.

## Results on the test host

`sysora replay` ran the agent over each test trace twice, with the 47 default rules alone and with the rules and the pack, and `sysora-ml compare` paired the two by run. Each model is scored on the runs of its own fault and the runs without a fault, and the row `all` on every run. Intervals are 95% bootstrap intervals over runs.

Recorded runs, 20:

| Model | Faults found, pack | Faults found, rules | Median delay, pack | Median delay, rules | False alarms, pack |
| --- | --- | --- | --- | --- | --- |
| `nano-memory` | 5 of 5 | 0 of 5 | 80 s | none | 0 |
| `nano-cpu` | 5 of 5 | 5 of 5 | 20 s | 60 s (−40 s, [−40, −40]) | 0 |
| `nano-io` | 5 of 5 | 5 of 5 | 20 s | 30 s (−10 s, [−10, −10]) | 0 |
| all | 15 of 15 | 10 of 15 | 20 s | 45 s | 0 |

Augmented runs of the test host, 300. `nano-memory` is scored on the copies of the leak runs and of the runs without a fault: 130 runs, 45 of them leaks.

| | Pack | Rules | Difference |
| --- | --- | --- | --- |
| Leaks found | 45 of 45 | 7 of 45 | recall +0.84, [0.74, 0.95] |
| Median delay | 90 s | 270 s | −180 s, [−200, −150] |
| False alarms per day | 7.73 | 6.76 | +0.97, [0.00, 3.00] |

The false alarms of the rules on the augmented runs are memory rules that fire once a shifted series is near 98%. The pack adds 2, both on a 60-second ramp of 5 points; of the 120 benign rises of the test host, it flagged those 2 and no step. A delay of 20 s is the two windows that the agent needs at or above the warning threshold before it raises a finding.

Against the acceptance of [E6](../../docs/research-plan.md#e6-behavioral-encoder-and-zero-shot-anomaly-detection), recall at least 0.10 above the rules at equal false alarms or false alarms at least 50% lower at equal recall, with intervals that exclude zero, `nano-memory` passes on both the recorded and the augmented runs. `nano-cpu` and `nano-io` match the rules in recall and false alarms and gain only in delay, which E6 does not count; they are shipped for that gain, which the [success criterion of the training plan](../../docs/model-training-plan.md#success-criterion) counts, and should be judged again on real hosts. The comparison is against B0, the default rules; B1 to B3 were not run.

The recorded test runs had 2.8 hours without a fault, so zero false alarms bounds the rate at about 25 a day with 95% confidence, and no lower: the bootstrap interval of zero width says only that no run had one. On this workstation itself, a host the models never saw, a 30-minute recording at 10 s replayed with the pack raised no finding; the highest scores were 0.19, 0.02 and 0.003.

## Limits

- One workstation, one kernel, three synthetic faults. A real leak, a real CPU saturation or a real disk saturation can look different, and a production host has workloads that the Lab does not.
- The benign rises of `nano-memory` are synthetic. It flags used memory that grows for about 90 seconds or more, whatever the cause: a process that allocates 12% of memory over 2 minutes and then stops raises a finding. On synthetic series it found leaks of 2.4 and 4.8 points a minute after 40 to 90 s at every level from 10 to 85% in use, and missed one of 1.2 points a minute above 50%.
- The pack adds findings and replaces none: the rules still run.

## Signature

`manifest.toml.sig` is an Ed25519 signature of `manifest.toml` by the project key `ed25519:e7b29ec01bb40d7c575cd4f86d90eb08748e44b41063a4e84b558d02add5ebc7`, id `9d99c37a9d7e5069`. Every build carries that key, so the pack verifies without any setting. It says who made the pack and that its manifest, and through the digests its weights, are unchanged. It does not say that the models are good. Any edit of `manifest.toml`, even adding a newline, breaks it: sign the pack again as [Releasing](../../docs/releasing.md#signing-the-model-pack) describes.

## Verify

```sh
sysora models verify --config <a file with models.dir pointing here>
sysora models list --config <the same file>
```

`models verify` prints `ok` for the three models and ends with `signature ok       key 9d99c37a9d7e5069`. `models list` shows three models loaded, 69.0 KiB of 100 MiB. From `0.1.0-alpha.3` the npm platform packages and the release tarballs carry this directory in `share/sysora/models` ([ADR 0021](../../docs/adr/0021-model-pack-next-to-the-binary.md)), and the container image carries it in `/usr/share/sysora/models`. `crates/models/tests/shipped_pack.rs` checks the digests of this directory and loads its three models at 10 s on every run of `cargo test`, so a pull request that damages the pack fails CI.
