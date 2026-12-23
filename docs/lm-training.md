# Language model data, training and evaluation

This page describes the code under `ml/` that prepares agent trajectories, trains a language model on them and scores the result by running its patches. It follows [the trajectory record](agent-runtime.md#the-trajectory-record), [trajectories and training](agent-runtime.md#trajectories-and-training) and experiments E13, E14 and E15 of the [research plan](research-plan.md).

## Status

- **No language model has been trained in this repository by these pipelines.** Nothing here ran on a GPU, no model, dataset or weights were downloaded, and no report or model card of a real run exists.
- The numpy losses are the tested reference. The code that drives torch, transformers, peft and bitsandbytes (`ml/src/sysora_ml/lm/torch_train.py` and `torch_losses.py`) was written without being executed. It is **unverified**. **Verify** it first on a tiny randomly initialised model on CPU, then on the target GPU. A parity test file (`ml/tests/test_lm_torch_parity.py`) compares the torch losses with the numpy ones and is skipped when torch is missing. It was not run while writing this page, because torch was not installed.
- The Reasoner, the general model of the agent, is the owner's own work. Nothing on this page trains it or decides how it is trained.
- The evaluation executor is **not a sandbox**. It runs trusted synthetic tasks only. Untrusted code belongs in the future sandbox of roadmap item I5.

The language model packages need only the standard library, except the numpy losses. The heavy libraries live in the optional `lm` extra and are imported inside functions, never at module import.

## Trajectory files

A trajectory file is JSON lines. Each line is one record with `schema = 1`, validated by `sysora-ml trajectories validate`. The record has the identity (role, model, provider, harness version, tool catalog hash, seed, task id, creation time), the events (messages with roles, tool calls with JSON arguments, observations stored as a hash, a size and a bounded excerpt, approvals and errors), the outputs (final answer, patches, reports), the outcomes (tests before and after, regression flag, patch applied, verifier verdict, human acceptance and `verified`), the cost, the provenance and a redaction note.

The provenance holds the repository id with its SPDX license, the incident id with its source (`lab`, `real` or `synthetic`), and the producing model with its terms: `open-weights-permissive`, `open-weights-restricted`, `hosted-forbids-training`, `operator-own` or `unknown`.

The reader is strict. Unknown keys, duplicate keys, bad UTF-8, `NaN` constants and deep nesting are rejected, and every error names its line. The bounds have safe defaults and can be lowered or raised with `--max-line-bytes` (1 MiB), `--max-events` (1000) and `--max-field-length` (65536). Other fixed bounds are the excerpt length (4096), the JSON depth (12), the JSON nodes (10000), patches and reports per record (64) and records per file (1000000).

## Redaction

`sysora-ml trajectories redact IN OUT` applies the built-in redactors to every string value of every record and writes the result with `redaction.applied = true` and the number of replacements per kind. The kinds are `secret` (tokens shaped like `sk-...`, bearer tokens and `AKIA...` keys), `private-key` (PEM blocks), `email`, `ip-address` (IPv4 and IPv6 outside the documentation ranges) and `home-path`. Placeholders look like `[REDACTED:email]`.

The patterns are linear in the length of the text, and `--max-scan` caps the length scanned per field, with a floor of 256. Structural keys, hashes and ids are not rewritten, and the command fails if a redacted record no longer parses. Custom redactors implement the `Redactor` protocol. Redaction finds patterns and not meaning, so **Verify** a sample by eye before publishing anything.

## Gates

`sysora-ml trajectories gates IN --purpose sft|preference|analysis --out DIR` writes `DIR/accepted.jsonl` and `DIR/rejected.json` with the reasons.

| Gate | Rule |
| --- | --- |
| privacy | The record went through redaction. Applies to every purpose, including `analysis`. |
| terms | Only `open-weights-permissive` and `operator-own` pass. `open-weights-restricted` needs `--allow-terms`. `hosted-forbids-training` and `unknown` can never be allowed. |
| license | The repository license is a permissive SPDX identifier from the allowlist, or operator owned. `--allow-license` adds identifiers. |
| poisoning | Only verified outcomes train. `sft` needs a verified `accept` verdict with no regression and no human rejection. `preference` needs a verified `accept` or `reject`. Unverified records are kept for analysis only. |
| contamination | Only when `--reference FILE` is given. A record is dropped when its task or patch matches a held-out item by normalized hash or by n-gram overlap above `--overlap` (default 0.8, `--ngram` default 5). |

`analysis` applies only the privacy gate.

## Splitting

`sysora-ml trajectories split IN --out DIR --seed N --held-out-fraction F` splits by group, so that no repository and no incident appears in two splits. Records that share either one are joined into one group, groups are assigned deterministically by the seed, and `--validation-fraction` and `--cutoff` (a time with a zone, groups with a later trajectory are held out) are optional. A checker reports every repository or incident found in two splits, and tests run it on the output.

## Training entry points

```console
$ sysora-ml lm sft     --config FILE [--dry-run] [--out DIR] [--format text|json]
$ sysora-ml lm qlora   --config FILE [--dry-run] [--out DIR] [--format text|json]
$ sysora-ml lm distill --config FILE [--dry-run] [--out DIR] [--format text|json]
$ sysora-ml lm dpo     --config FILE [--dry-run] [--out DIR] [--format text|json]
```

The configuration is strict TOML with `schema = 1`. Unknown keys are rejected and every range is checked. The base model must name a `revision` that is a full 40-character commit id, never a branch, a tag or an abbreviation, and a `license`. Relative paths are resolved against the directory of the configuration.

| Table | Keys |
| --- | --- |
| root | `schema`, `method`, `name`, `seed` |
| `[base_model]` | `repository`, `revision`, `license` |
| `[data]` | `trajectories`, `validation`, `card`, `template` (`chatml` or `plain`), `max_length`, `overflow` (`drop` or `truncate`), `packing`, `token_counter` (`bytes`, `words` or `chars4`), `allow_restricted_terms`, `references`, `ngram`, `overlap` |
| `[training]` | `epochs`, `batch_size`, `gradient_accumulation`, `learning_rate`, `weight_decay`, `warmup_ratio`, `scheduler`, `max_grad_norm`, `loss_normalization` (`token` or `sequence`), `bf16`, `attention` (`sdpa`, `eager` or `flash_attention_2`), `gradient_checkpointing` |
| `[lora]` | `rank`, `alpha`, `dropout`, `target_modules` |
| `[quantization]` | `bits` (4), `type` (`nf4` or `fp4`), `double_quant`, `compute_dtype` |
| `[distillation]` | `mode` (`outputs` or `logits`), `temperature`, `alpha`, `teacher_outputs`, and `[distillation.teacher_model]` with `repository`, `revision`, `license`, `terms` |
| `[preference]` | `loss` (`sigmoid` or `ipo`), `beta`, `reference` (`adapter-disabled` or `frozen-copy`), `max_pairs_per_task` |
| `[model_shape]` | `layers`, `hidden_size`, `intermediate_size`, `vocab_size`, `attention_heads`, `kv_heads`, `tie_embeddings`, used only for the memory estimate |

The methods:

- `sft` fine-tunes on gated trajectories. `[lora]` is optional.
- `qlora` is `sft` with a 4-bit NF4 quantized base and LoRA adapters. It needs `[lora]` and `[quantization]`.
- `distill` mixes a teacher with hard labels. In the `logits` mode the loss is `alpha * T^2 * KL(teacher || student)` at temperature `T` plus `(1 - alpha)` times the hard-label cross-entropy, and the teacher model must be pinned with its terms, which cannot forbid training. In the `outputs` mode the teacher outputs are a trajectory file produced by the teacher, gated like any other, and the loss weights teacher examples by `alpha` and hard examples by `1 - alpha`.
- `dpo` optimizes preferences with the sigmoid loss, or with IPO when `loss = "ipo"`, from pairs of a verified accepted and a verified rejected trajectory of the same task. The reference log-probabilities come from the same model with the adapter disabled or from a frozen copy.

Packing needs `attention = "flash_attention_2"` and is refused for `dpo` and for the `outputs` mode.

### From trajectories to examples

The loader applies the gates again and refuses the whole file if any record fails, so training never sees data that skipped a gate. Training and validation files may not share a repository or an incident, and trajectory ids must be unique. A chat template renders the events: system and user messages, tool observations, approvals and errors are context, and only assistant messages, tool calls and the final answer carry loss. Examples longer than `max_length` are dropped or truncated, and examples without a trained token are skipped. The batcher pads, packs when asked and shuffles deterministically by seed and epoch.

### Dry runs

`--dry-run` validates the configuration and the data, prints the plan and imports nothing heavy. The plan lists the number of examples, the tokens counted by the configured counting function, the steps, the data card, the memory estimate for `qlora` and which backend packages are installed. The counting functions are not the tokenizer, so the token counts are estimates, and the plan says so. The memory estimate is computed from `[model_shape]`, is clearly labelled as an estimate that must be measured, and is `unavailable` when the shape is missing or the method is not `qlora`. It leaves out the CUDA context, allocator fragmentation and kernel workspaces.

With `--out DIR` the command writes `report.json` and `MODEL_CARD.md`. A dry run states plainly that no training ran, and the files of a dry run say so. A real run needs `--out`, the data card (which must validate, be of the kind `trajectories` and have the purpose of the method) and the installed `lm` extra, and it refuses to overwrite existing outputs.

### What the real run is

The torch code is a plain training loop: transformers loads the pinned revision (never with remote code), peft adds the adapters, bitsandbytes quantizes the base for `qlora`, and the torch losses mirror the numpy ones. It writes the adapter, or the full model without LoRA, to `DIR/adapter` or `DIR/model`. TRL and `datasets` are pinned in the extra but the code does not import them. **Verify** each step before trusting a result: the loop, the adapter-disabled reference, the teacher logits path and the saving have never been executed. Tests cover the reporting path with a stand-in trainer, and nothing more.

### Numpy reference losses

`ml/src/sysora_ml/lm/losses.py` has the masked token cross-entropy with token or sequence normalization, the forward KL with temperature, the distillation mix, the weighted example loss, the sigmoid DPO and IPO losses with reward margins and preference accuracy, perplexity and token accuracy. Tests check them against values computed by hand on tiny arrays, and check large logits, masks and invalid input.

### Pinned libraries

The `lm` extra of `ml/pyproject.toml` pins `torch==2.16.0`, `transformers==5.27.1`, `peft==0.22.0`, `trl==1.20.0`, `bitsandbytes==0.51.0`, `accelerate==1.16.0`, `datasets==5.2.0` and `gguf==0.19.0`, plus `numpy>=1.26`. `uv lock` resolves them together into `ml/uv.lock`. The CI job syncs without extras, so it installs none of them.

## Evaluation by execution

`sysora-ml lm eval --tasks DIR --attempts FILE [--baseline-attempts FILE] [--format text|json] [--seed N]` scores a model by running what it proposes, never by text similarity. Further options are `--resamples`, `--rank K`, `--allow-partial`, `--check-tasks`, `--path` and `--max-output-bytes`.

**The executor is not a sandbox.** `LocalExecutor` runs argv lists without a shell, with a scrubbed environment, in a temporary copy of the workspace, with a wall-clock timeout that kills the whole process group and a cap on the output. It does not isolate the filesystem, the network or the user. Use it only for trusted synthetic tasks.

A task is a directory `TASKS/<name>/` with `task.toml` or `task.json`, a `workspace/` and a `hidden/` overlay. A patch task lists the fail-to-pass and pass-to-pass tests with the test command as an argv list in which `{test}` stands for the test id, plus timeouts. A diagnosis task gives the ground truth from a fault timeline: the mechanism class and the culprit entities, or an abstention. Attempts are JSON lines with a unified diff or a diagnosis record and the counts of tool calls.

Patches are applied with `git apply` in the copy, first with `--check`. A patch is refused before anything runs when it has an absolute path, a `..` component, a `.git` path, a symlink, a binary hunk or a path of the hidden tests, or when it is empty or too large. The outcomes are `resolved`, `patch_not_applied`, `tests_failed`, `regression` (a pass-to-pass test failed), `timeout` and `unverified`. An attempt whose tests could not be run is `unverified`, counts as not resolved, and is never reported as verified.

The metrics are the resolution rate, the regression rate and the validity rate of tool calls with Wilson intervals, the bootstrap of the paired difference for two arms over the same tasks and seeds, aggregation over seeds, and for diagnoses the exact match of the mechanism, the culprit hit at k and the correctness of abstaining. Missing tasks or seeds are an error unless `--allow-partial` is given.

## GGUF export

`sysora-ml lm gguf --config FILE --dry-run [--converter-path PATH]` prints the exact argv lists it would run, a conversion and then a quantization, and the notice text. The configuration pins the converter: the repository URL, a 40-character `commit`, the `script` path, the expected git blob id of the script and its license, plus the merged model directory, the output path, the `outtype`, the `quantization` from an allowlist and the base model repository, 40-character revision and license. A branch name or an abbreviated sha is refused. With `--converter-path` the local copy is checked offline by computing `sha1("blob <size>\0" + data)` and comparing it with the pinned blob id. The quantize step is skipped when the quantization equals the native `outtype`. Without `--dry-run` the command runs the argv lists with no shell, only after the blob check, and never downloads anything.

The generated notice carries the Apache-2.0 section 4 obligations of [redistribution](third-party-models.md#redistribute-bundle-or-publish-our-own-derivatives): the license copy, the notices, the marking of modified files, the absence of trademark rights and the lineage of the base model and revision.

The example configuration, `ml/tests/fixtures/lm/gguf.toml`, uses the converter `convert_hf_to_gguf.py` of `https://github.com/ggml-org/llama.cpp` at commit `cecd4219456a60216d48268de6c8404e3834840c`, whose git blob id is `254c5fa3f83fbb3902457f177e6f6af65ffdc970`, under the MIT license. This is **an example pin to re-verify at use time**. It was read from the GitHub API on 2026-12-18, and the blob id was recomputed from the downloaded file once by hand. The tests do not use the network, and they cover the argv building, the refusals and the blob check on small files. The real conversion and quantization were never run.

## What is verified and what is not

| Part | State |
| --- | --- |
| Trajectory reader, redaction, gates, splitting | Implemented and covered by tests on synthetic data |
| Data cards | Implemented and covered by tests, see [dataset cards](datasets.md) |
| Configurations, examples, loss masks, batching | Implemented and covered by tests |
| Numpy losses | Tested against hand-computed values |
| Memory estimate | Computed by a formula and checked by hand on a tiny shape, **not measured** |
| Reports and model cards | Tested, a dry run says that no training ran |
| Evaluation by execution | Tested on tiny synthetic tasks with `git apply`, not a sandbox |
| GGUF argv and blob check | Tested, never executed against a real model |
| Torch glue for the four methods | **Unverified**, never run, no GPU, parity tests not run |
| Any trained model | None exists |
