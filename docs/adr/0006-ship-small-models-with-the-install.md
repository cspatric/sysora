# 0006. Ship the small models with the install; connect only the Reasoner

- **Status:** Accepted
- **Date:** 2026-12-11
- **Deciders:** Project owner

## Context

Sysora uses five model tiers ([models.md](../models.md#model-tiers-what-runs-where)). Tiers 0 to 3 are small: code with no weights, the Nano micro-agents, the Predictor, and the Hub's Embed and Verifier models. Together they come to a few MB on a host and tens of MB at the Hub (estimates). Tier 4, the Reasoner, is a 1.5B–4B LLM of about 1–3 GB at Q4. It is central and optional.

The earlier proposal bundled at most the Nano models, pulled the Predictor and the Hub models with `sysora models pull`, and never bundled third-party weights.

The project owner wants a user to install the library **already with the smaller models**, and to have to care only about the **larger model**: its connection and the settings around it.

Constraints that stay in force: `npm install` must not download heavy models or install a privileged service; anything that is downloaded uses a pinned revision and hash verification; host models share a 100 MB budget ([ADR 0004](0004-host-model-memory-budget.md)); no data leaves the network by default.

## Decision

We will ship every model except the Reasoner **inside the release**, and make the Reasoner the **only model the user has to set up**.

1. **Tiers 0 to 3 come with the install.** The weights are files in the published packages. No install script downloads them, nothing is fetched at first start, and the agent works offline from the first run.
2. **Tier 4 is never bundled.** It is optional, large and dependent on the hardware it runs on.
3. **Bundled weights are described by a manifest**: model id, version, SHA-256 of each file, license and source, and the feature schema version the model expects. The agent checks the hashes and the schema version when it loads a model. A model that fails the check, or does not fit the host budget, is not loaded. The agent falls back to tier 0 statistics and reports it.
4. **The release pipeline obtains the weights, not the user.** It takes Sysora's own weights from the model registry and third-party weights from the original publisher at the pinned revision, verifies them and packages them.
5. **A third-party model may be bundled only when all of these hold.** Its license allows redistribution and the Apache-2.0 §4 obligations are met in the package (license text, notices, changes marked; see [third-party-models.md](../third-party-models.md#usage-patterns)). The license review is current for the pinned revision. The model has beaten a Sysora or statistical baseline in benchmarks, so nothing is shipped that is not used. Otherwise it is pulled on demand.
6. **The Reasoner is configured on the Hub.** Agents never contact it. The user picks one of four options: leave it unconfigured (the default); pull a local model with `sysora models pull reasoner-4b` and let the Hub serve it; point the Hub at an OpenAI-compatible endpoint the user runs; or point it at an external API. An endpoint outside the user's own network is an explicit opt-in, and the evidence sent to it is redacted first.
7. **`sysora models pull` remains for models that are not in the release**: the Reasoner and any optional larger or third-party variant.

## Alternatives considered

- **Download the small models on first run** — keeps the package smaller, but needs network access at first start, adds a failure mode, and breaks offline and air-gapped installs, which the specification asks to support.
- **A separate models package that the user installs** — one more step, which is what this decision removes. Splitting the weights into packs that are installed automatically as dependencies is still possible (see the follow-ups).
- **Bundle the Reasoner as well** — 1–3 GB per install for a component most hosts never run, and against the rule that `npm install` does not download heavy models.

## Consequences

- **Positive:** the first start works offline and needs no model setup. The one optional step is connecting the Reasoner. Binary and weights are released and tested as a unit, so they cannot drift apart.
- **Negative:** packages get larger (a few MB on a host at the starting sizes, tens of MB for the Hub's models; both are estimates). A model fix needs a new release. Bundling third-party weights creates redistribution obligations. The pipeline has to build the weights reproducibly from pinned inputs.
- **Follow-ups:**
  - The first trained weights exist: the three Nano models of [`sysora-trained`](../../models/sysora-trained/README.md), which an install carries from `0.1.0-alpha.3`, with Lab evidence only. A build from source contains tier 0 only until a pack is installed, and no Predictor exists. This ADR fixes how models are delivered, not that they are good.
  - Decide whether weights are **embedded in the binary or shipped as files** next to it. Files make `sysora models list` and verification easy and let the Lab swap weights without a rebuild. Embedding gives a single executable. [ADR 0021](0021-model-pack-next-to-the-binary.md) proposes files next to the binary, and the npm packages, the release tarballs and the container image carry the pack that way from `0.1.0-alpha.3`.
  - Split the weights into a **host pack** and a **Hub pack**, so that a monitored host does not carry the Hub's models. Set a download-size budget for the host pack.
  - The manifest format is defined ([the model pack](../observers.md#the-model-pack)). Whether to add a signature to the hash is still open (the specification says "hash/signature").
  - Define the Reasoner settings and its health check, and how `sysora doctor` reports them.
