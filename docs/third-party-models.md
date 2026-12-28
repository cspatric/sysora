# Third-party models: license review

This page records what the **official sources** say about the license of each third-party model Sysora might use, which exact revision was checked, and what that means for an open-source library.

> This is an engineering review, **not legal advice**. Have someone qualified review it before the first public release.

- **Checked on:** 2026-12-11.
- **Sources read:** the official Hugging Face repositories: the model card (YAML front matter and body), the `LICENSE` file when one exists, and the Hugging Face API metadata (`sha`, `lastModified`, license tags, parameter count).
- **Scope:** each verdict holds **only for the revision listed below**. Licenses can change between revisions, so pin the revision and re-check before every release.

## Bottom line

Yes, the shortlisted models can be used in an Apache-2.0 open-source library, with these conditions:

1. Every shortlisted model declares **Apache-2.0** (the one MIT-licensed model is an upstream base, not a candidate).
2. **Never use** `ibm-research/ttm-research-r2`. It is `cc-by-nc-sa-4.0`, "research-use only". Use `ibm-granite/granite-timeseries-ttm-r2` instead. The [additions of 2026-12-11](#additions-of-2026-12-11) name more models that must not be used, among them TimesFM 3.0.
3. **Pull on demand by default, and bundle only what has earned its place.** If Sysora downloads weights from the original repository at a pinned revision, on the user's request, Sysora does not redistribute them and carries far fewer obligations. [ADR 0006](adr/0006-ship-small-models-with-the-install.md) allows bundling a small third-party model in the install when it has beaten the baselines and the obligations below are met. See [Usage patterns](#usage-patterns).
4. One open qualifier: the card of `allenai/OLMo-2-0425-1B-Instruct` says the model is "intended for research and educational use" next to its Apache-2.0 statement. Do not ship derivatives of that variant until this is clarified.

## Review results

| Model | Declared license | `LICENSE` file in repo | Upstream base (license) | Parameters | Verdict |
|---|---|---|---|---|---|
| [sentence-transformers/all-MiniLM-L6-v2](https://huggingface.co/sentence-transformers/all-MiniLM-L6-v2) | Apache-2.0 | Not found | nreimers/MiniLM-L6-H384-uncased (MIT) | 22,713,728 | OK. Training data (about 1B sentence pairs) is listed without license terms. |
| [amazon/chronos-bolt-tiny](https://huggingface.co/amazon/chronos-bolt-tiny) | Apache-2.0 | Not found | google/t5-efficient-tiny (Apache-2.0) | 8,652,672 | OK for the weights. The card says the companion GitHub package is "intended for research purposes": read that package's own license before depending on it. |
| [ibm-granite/granite-timeseries-ttm-r2](https://huggingface.co/ibm-granite/granite-timeseries-ttm-r2) | Apache-2.0 | Not found | Not stated | 805,280 (the card says "starting from 1M params") | OK. Do **not** confuse with `ibm-research/ttm-research-r2` (CC-BY-NC-SA-4.0). |
| [Qwen/Qwen3-4B](https://huggingface.co/Qwen/Qwen3-4B) | Apache-2.0 | Yes, standard Apache-2.0 text ("Copyright 2024 Alibaba Cloud") | Qwen/Qwen3-4B-Base (Apache-2.0) | 4,022,468,096 | OK. |
| [Qwen/Qwen3-1.7B](https://huggingface.co/Qwen/Qwen3-1.7B) | Apache-2.0 | Yes, same text | Qwen/Qwen3-1.7B-Base (Apache-2.0) | 2,031,739,904 | OK. |
| [Qwen/Qwen3-0.6B](https://huggingface.co/Qwen/Qwen3-0.6B) | Apache-2.0 | Yes, same text | Qwen/Qwen3-0.6B-Base (not checked) | 751,632,384 | OK for the model itself. Reference only, not shortlisted. |
| [Qwen/Qwen2.5-Coder-1.5B-Instruct](https://huggingface.co/Qwen/Qwen2.5-Coder-1.5B-Instruct) | Apache-2.0 | Yes, same text | Qwen/Qwen2.5-Coder-1.5B (Apache-2.0), itself based on Qwen/Qwen2.5-1.5B (not checked) | 1,543,714,304 | OK. |
| [HuggingFaceTB/SmolLM2-135M-Instruct](https://huggingface.co/HuggingFaceTB/SmolLM2-135M-Instruct) | Apache-2.0 | Not found | HuggingFaceTB/SmolLM2-135M (Apache-2.0) | 134,515,008 | OK. Post-training used public datasets and UltraFeedback (DPO) without license terms in the card. |
| [HuggingFaceTB/SmolLM3-3B](https://huggingface.co/HuggingFaceTB/SmolLM3-3B) | Apache-2.0 | Not found | HuggingFaceTB/SmolLM3-3B-Base (Apache-2.0) | 3,075,098,624 | OK. |
| [allenai/OLMo-2-0425-1B](https://huggingface.co/allenai/OLMo-2-0425-1B) | Apache-2.0 | Not found | n/a (this is the base) | 1,484,916,736 | OK. "The code and model are released under Apache 2.0." |
| [allenai/OLMo-2-0425-1B-Instruct](https://huggingface.co/allenai/OLMo-2-0425-1B-Instruct) | Apache-2.0 | Not found | allenai/OLMo-2-0425-1B-RLVR1 (an intermediate checkpoint named by the card, not checked) | 1,484,916,736 | **Caution.** The card adds "intended for research and educational use". Use the base model for our own fine-tuning, and clarify before shipping Instruct-derived weights. |
| [ibm-research/ttm-research-r2](https://huggingface.co/ibm-research/ttm-research-r2) | CC-BY-NC-SA-4.0 | Not checked | n/a | n/a | **Do not use.** Research use only, non-commercial. |

Notes on the table:

- "Not found" for the `LICENSE` file means no file with that exact name at the repository root. For the SmolLM and OLMo repos the API file listing confirms it; for MiniLM, Chronos and TTM only that path was tried. In those repos the card metadata is the only license declaration.
- Parameter counts are the exact `safetensors.total` values from the Hugging Face API. The cards state rounded figures (for example "135M", "4.0B").
- "Not checked" means the upstream repository was not read in this review.

## Pinned revisions

The review applies to these exact commits (from the Hugging Face API on 2026-12-11):

| Repository | Revision (`sha`) | Last modified |
|---|---|---|
| sentence-transformers/all-MiniLM-L6-v2 | `1110a243fdf4706b3f48f1d95db1a4f5529b4d41` | 2026-06-01 |
| amazon/chronos-bolt-tiny | `a0e552de83495b5c28c14c71c374f3e33280b340` | 2025-11-21 |
| ibm-granite/granite-timeseries-ttm-r2 | `d6a79570cac0f33d526601cd3a0fc7c80a8f9a2f` | 2025-02-26 |
| Qwen/Qwen3-4B | `1cfa9a7208912126459214e8b04321603b3df60c` | 2025-07-26 |
| Qwen/Qwen3-1.7B | `70d244cc86ccca08cf5af4e1e306ecf908b1ad5e` | 2025-07-26 |
| Qwen/Qwen3-0.6B | `c1899de289a04d12100db370d81485cdf75e47ca` | 2025-07-26 |
| Qwen/Qwen2.5-Coder-1.5B-Instruct | `2e1fd397ee46e1388853d2af2c993145b0f1098a` | 2025-01-12 |
| HuggingFaceTB/SmolLM2-135M-Instruct | `12fd25f77366fa6b3b4b768ec3050bf629380bac` | 2025-09-22 |
| HuggingFaceTB/SmolLM3-3B | `a07cc9a04f16550a088caea529712d1d335b0ac1` | 2025-09-10 |
| allenai/OLMo-2-0425-1B | `a1847dff35000b4271fa70afc5db10fd29fedbdf` | 2025-05-28 |
| allenai/OLMo-2-0425-1B-Instruct | `48d788eca847d4d7548f375ad03d3c9312f6139e` | 2025-04-30 |

Upstream bases that were checked:

| Repository | License | Revision (`sha`) |
|---|---|---|
| nreimers/MiniLM-L6-H384-uncased | MIT | `3276f0fac9d818781d7a1327b3ff818fc4e643c0` |
| google/t5-efficient-tiny | Apache-2.0 | `3441d7e8bf3f89841f366d39452b95200416e4a9` |
| Qwen/Qwen3-4B-Base | Apache-2.0 | `906bfd4b4dc7f14ee4320094d8b41684abff8539` |
| Qwen/Qwen3-1.7B-Base | Apache-2.0 | `ea980cb0a6c2ae4b936e82123acc929f1cec04c1` |
| Qwen/Qwen2.5-Coder-1.5B | Apache-2.0 | `df3ce67c0e24480f20468b6ef2894622d69eb73b` |
| HuggingFaceTB/SmolLM2-135M | Apache-2.0 | `93efa2f097d58c2a74874c7e644dbc9b0cee75a2` |
| HuggingFaceTB/SmolLM3-3B-Base | Apache-2.0 | `d78a42f79198603e614095753484a04c10c2b940` |

## Additions of 2026-12-11

A second pass looked at time-series foundation models for the host plane and at language models for the Reasoner and the Coder, for the [research plan](research-plan.md#datasets-and-reference-models). It read the **metadata** of each repository from the Hugging Face API, which gives the licence tag, the exact parameter count, the revision and the date. It did **not** repeat the full review of the table above: the card text, the upstream base and the training data statements still have to be read before any of these models is used, bundled or published in a derivative.

### Candidates, metadata checked

| Repository | Declared licence | Licence file in the repository | Parameters | Revision (`sha`) | Last modified |
|---|---|---|---|---|---|
| Datadog/Toto-2.0-4m | Apache-2.0 | Not found. The GitHub repository `DataDog/toto` is Apache-2.0 | 4,144,448 | `8306a9801cf98c0f5ffe4b2dcc8f496e616d84d9` | 2026-06-04 |
| Datadog/Toto-2.0-22m | Apache-2.0 | Not found, as above | 21,915,584 | `685e4ae3e2be8d8998025e53dd98e7fdcb296a89` | 2026-06-04 |
| amazon/chronos-3-tiny | Apache-2.0 | Not found | 24,742,254 | `2e83f1493447bff4ff28c9e810298afca3d52273` | 2026-12-04 |
| amazon/chronos-2 | Apache-2.0 | Not found | 119,477,664 | `29ec3766d36d6f73f0696f85560a422f50e8498c` | 2026-06-05 |
| ibm-granite/granite-timeseries-ttm-r3 | Apache-2.0 | Not found | 1,414,514 | `ea17cfd2e3edcaea21eb8dcecd18bf88971482fa` | 2026-07-02 |
| ibm-granite/granite-timeseries-tspulse-r1 | Apache-2.0 | Not found | 1,084,330 | `2e64fcdc2a06d3565dfadaf0065c0ab5055f80f2` | 2026-03-07 |
| google/timesfm-2.5-200m-pytorch | Apache-2.0 | Not found | 231,289,280 | `1d952420fba87f3c6dee4f240de0f1a0fbc790e3` | 2025-10-02 |
| openbmb/MiniCPM5-2B | Apache-2.0 | Not found | 2,516,756,480 | `42433e90dad95123ab87729fd7011e7110629556` | 2026-11-09 |
| ibm-granite/granite-4.2-3b | Apache-2.0 | Not found | 3,659,737,600 | `4e9c275e232f10211ec88644d106a1f6a1b60e06` | 2026-10-20 |
| Qwen/Qwen3.5-4B | Apache-2.0 | Yes | 4,659,865,088 | `851bf6e806efd8d0a36b00ddf55e13ccb7b8cd0a` | 2026-03-02 |
| Qwen/Qwen3.5-2B | Apache-2.0 | Yes | 2,274,069,824 | `15852e8c16360a2fea060d615a32b45270f8a8fc` | 2026-03-02 |
| Nanbeige/Nanbeige4.3-3B | Apache-2.0 | Not found | 4,169,800,704 | `2840e39d4ab71e0b7fc34c9ee2b3acfcae134a12` | 2026-12-11. It changed on the day it was read, so pin it again before use |
| google/gemma-4-E4B-it | Apache-2.0 | Not found | 7,996,156,490 | `4ecc2ba63bcac23ba4a767fc87025b1450f84c9c` | 2026-11-03. Earlier Gemma releases used their own terms of use, so read this card and its licence page in full |
| Qwen/Qwen2.5-Coder-7B-Instruct | Apache-2.0 | Yes | 7,615,616,512 | `c03e6d358207e414f1eca0bb1891e29f1db0e242` | 2025-01-12 |
| SWE-bench/SWE-agent-LM-7B | Apache-2.0 | Yes | 7,615,616,512 | `a44fce0216647696a7437126e82fc1eaa34008d7` | 2025-07-13. Fine-tuned from Qwen2.5-Coder-7B-Instruct, per its metadata |
| ByteDance-Seed/Seed-Coder-8B-Instruct | MIT | Not found | 8,250,462,208 | `1c5af72afa21c22c9272a0b60a3a404195e88fcd` | 2025-06-06 |

Two further repositories were seen with an Apache-2.0 tag and counted: `amazon/chronos-bolt-mini` (21,236,096 parameters) and `amazon/chronos-3-mini` (46,430,990 parameters). They need the same full review as the table.

### Do not use, checked

| Repository | Declared licence | Why |
|---|---|---|
| google/timesfm-3.0-pytorch | `timesfm-non-commercial-license-v1.0` | The licence text limits use to non-commercial and non-production purposes, and says that using the model to train, fine-tune or distill other models for commercial use is not a non-commercial purpose. That rules it out even as a teacher |
| Salesforce/moirai-2.0-R-small | CC-BY-NC-4.0 | Non-commercial |
| NX-AI/TiRex | `nx-ai-community-license` (tagged "other") | A community licence with conditions on larger organizations. Read it before any consideration |
| ibm-research/ttm-research-r2 | CC-BY-NC-SA-4.0 | Already listed above |

The GitHub repositories of several of these projects are Apache-2.0 while the weights carry another licence, as the TimesFM repository shows: `google-research/timesfm` is Apache-2.0 and the 3.0 weights are not. The licence of the code says nothing about the licence of the weights.

## Used for training

`sysora-ml teach` ([distillation](training.md#distillation-from-a-forecasting-model)) downloads `amazon/chronos-bolt-tiny` at the revision pinned above and scores recorded runs with it on the machine that trains. The weights are not redistributed, and no model of `sysora-trained` was trained with a teacher. The direct dependencies of the `train` and `teacher` extras of `ml/`, which are never shipped, declare these licenses on PyPI, as read on 2026-12-16 for the versions in `ml/uv.lock`:

| Package | Version | License |
|---|---|---|
| `chronos-forecasting` | 3.0.0 | Apache-2.0, with the Apache-2.0 text as `LICENSE` in its GitHub repository |
| `torch` | 2.15.0 | Apache-2.0 AND Apache-2.0 WITH LLVM-exception AND BSD-2-Clause AND BSD-3-Clause AND BSL-1.0 AND ISC AND MIT AND Zlib |
| `numpy` | 2.5.5 | BSD-3-Clause AND 0BSD AND MIT AND Zlib AND CC0-1.0 |

Their own dependencies were not reviewed.

## Usage patterns

### Pull on demand (the default)

`sysora models pull hf:<owner>/<name> --revision <commit>` downloads a pack from a repository at a **pinned revision** and verifies its signature or the digest of its manifest and the hash of every file before it installs anything, see [`models pull`](cli.md#models-pull) and [ADR 0043](adr/0043-distribution-trust.md). It needs a build with the `registry-http` option, and it expects a pack in the Sysora format (`manifest.toml` and safetensors files), not an arbitrary repository of weights: a third-party model must first be converted and signed by someone who then publishes the key. It has never been run against Hugging Face. **Verify.** Sysora's own repository then contains only the model identifier, revision, expected hashes and license metadata, and never the weights.

- Sysora does not redistribute the weights, so Apache-2.0 §4 obligations stay with whoever redistributes.
- `sysora models list` should show each model's license and source so users know what they are running.
- Pull from the **original publisher** or from Sysora's own repository. GGUF files from third-party repackagers (the size figures in [models.md](models.md) come from such repositories) are separate repositories with their own license metadata and no guarantee about how they were produced. Review them separately, or build the GGUF in Sysora's own pipeline from the pinned original.

### Redistribute (bundle, or publish our own derivatives)

[ADR 0006](adr/0006-ship-small-models-with-the-install.md) allows bundling a small third-party model in the install, but only when its license permits redistribution, this review is current for the pinned revision, and the model has beaten a Sysora or statistical baseline. The release pipeline, not the user, fetches the weights from the original publisher at the pinned revision, verifies them and adds the notices below.

This applies when weights are shipped inside a package, or when we publish fine-tuned adapters, merged weights or GGUF quantizations of a third-party model. Apache-2.0 §4 then requires, at minimum:

- giving recipients a copy of the Apache-2.0 license;
- keeping the copyright, patent, trademark and attribution notices, and any `NOTICE` content;
- marking modified files with prominent notices that they were changed.

Also:

- The license grants **no trademark rights** (§6). Do not name a derivative as if it were an official release (for example, as an official Qwen model). Name the base model and revision in the model card as lineage instead.
- Publish a model card with the base model, exact revision, what was changed, training data and its licenses, and the license of the result. Never claim from-scratch pretraining for a derived model.
- Ship a `THIRD_PARTY_LICENSES` (or `NOTICE`) file with the package. The Apache-2.0 text can be copied from <https://www.apache.org/licenses/LICENSE-2.0>.

## Residual risks and unknowns

1. **Training-data provenance.** The model license covers the weights. The cards generally do not state the licenses of the data the models were trained on (for example, MiniLM's sentence pairs, SmolLM2's DPO data, the OLMo data mixes). This is a risk the ecosystem broadly accepts, but it is not a guarantee.
2. **No `LICENSE` file in most non-Qwen repositories.** The metadata and card text are the only declarations. When redistributing, copy the license text and any attribution from the card.
3. **Cards are silent on derivatives.** None of the cards explicitly addresses fine-tuning, quantization or commercial use. Under Apache-2.0 these are generally permitted, subject to §4, but they are not stated by the authors.
4. **Revisions move.** The review covers the revisions above only.
5. **Unchecked upstreams.** Qwen3-0.6B-Base and Qwen2.5-1.5B were not read.
6. **Our own training data.** If synthetic training data is generated with a proprietary LLM API, check that provider's terms: many restrict using outputs to develop competing models. The Lab's ground truth from controlled fault injection avoids the question and should be the primary source.
7. **Datasets and benchmarks** listed in [models.md](models.md#datasets-and-references-verify-license-availability-and-fit) have not had a full license review. The licences that were read on 2026-12-11 are recorded in the [research plan](research-plan.md#data-for-the-host-plane), with each one marked checked or reported.

## Checklist: adding a model

1. Read the official model card and `LICENSE`. Record the declared license, the revision (`sha`) and the date.
2. Check the upstream base model's license. Walk up the chain as far as the cards declare it.
3. Look for research-only or non-commercial variants of the same model, and never use them.
4. Pin the revision and the file hashes in the model registry.
5. Decide between pull-on-demand and bundling (bundling needs the conditions in [ADR 0006](adr/0006-ship-small-models-with-the-install.md)). If redistributing, add the notices described above.
6. Document lineage and modifications in our own model card.
7. Re-verify before every release.
