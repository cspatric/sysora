# Distribution and product

> Proposal. The only things published are the pre-releases `v0.1.0-alpha.1`, `v0.1.0-alpha.2` and `v0.1.0-alpha.3`, on GitHub with their container images on `ghcr.io`, and npm packages: the three of `0.1.0-alpha.1`, and the x86_64 package also at `0.1.0-alpha.2` and `0.1.0-alpha.3`, as the registry served them on 2026-12-23. Nothing is published to crates.io. Package names are unverified and may change.
>
> Status. The repository builds a static binary and a container image, and the release workflow published both for `v0.1.0-alpha.1`, `v0.1.0-alpha.2` and `v0.1.0-alpha.3`. A maintainer published the npm packages by hand from the tarballs, and not every package has the latest version. It also has a systemd unit and Kubernetes manifests. `sysora models pull`, the Hub and the Reasoner are built behind Cargo features that no release enables. [What exists today](#what-exists-today) separates those from the `npm` job of the release workflow, which has not run, and from the signing of releases, which no tag has exercised.

## Ecosystem

Sysora Core (daemon), Nano (micro-agents), Predictor, Reasoner/Cortex, Verifier, Hub, Lab, Bench, SDK and Console.

## Channels

| Channel | Content | Status |
|---|---|---|
| GitHub | Source code and releases, in one monorepo ([ADR 0005](adr/0005-single-monorepo-under-apache-2-0.md)) | The source is published. The release workflow ran for the tags `v0.1.0-alpha.1` on 2026-12-14, `v0.1.0-alpha.2` on 2026-12-15 and `v0.1.0-alpha.3` on 2026-12-16, and created for each a pre-release with two tarballs and their SHA-256 files. |
| crates.io | Rust crates | Conceptual. The workspace sets `publish = false`. |
| npm | The `sysora` launcher and one package with the binary per platform. The read-only SDK `@sysora/sdk` is in [`packages/sdk`](../packages/sdk/README.md), tested by CI and **not published**, see [SDK and integrations](#sdk-and-integrations). | Built and tested from the release artifacts in [`packages/npm`](../packages/npm/README.md). `0.1.0-alpha.1` was published by hand on 2026-12-14, under the dist-tag `next`, and the registry also points `latest` at it. On 2026-12-23 the registry served `@sysora/cli-linux-x64` at `0.1.0-alpha.2` and `0.1.0-alpha.3`, with `next` on the last, while `sysora` and `@sysora/cli-linux-arm64` were still at `0.1.0-alpha.1`, so `npm install -g sysora@next` installed `0.1.0-alpha.1`. Later versions are meant to come from the release workflow, which has not run, see [Publishing to npm](#publishing-to-npm). |
| Hugging Face | Model weights, adapters and datasets | Conceptual. The weights of `sysora-trained` ship inside the packages below, and nothing is published on Hugging Face. |
| Docker Hub / other registry | Hub and Lab images | Conceptual. The agent image is on `ghcr.io/cspatric/sysora`, see below. |
| Project site | Documentation, installation, architecture, model cards, benchmarks, security guides | Conceptual. The documentation is in `docs/`. |

## What exists today

| Artifact | Status |
|---|---|
| Static `sysora` binary for `x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl` | `.github/workflows/release.yml` builds it on a `v*` tag, in a tarball with `LICENSE`, `README.md`, the unit file and the example configuration, and a SHA-256 file. From `v0.1.0-alpha.3` the tarball also holds the `sysora-trained` pack in `share/sysora/models`, which the workflow checks with the binary it has just built. The workflow ran for `v0.1.0-alpha.1`, `v0.1.0-alpha.2` and `v0.1.0-alpha.3`. Both builds passed each time, and each binary ran `sysora version` on a runner of its own architecture. The x86_64 binary, which is `static-pie` linked, also ran `sysora version` and `sysora doctor` on a development host. The aarch64 binary has run nothing beyond that step. |
| Container image `ghcr.io/cspatric/sysora` for `linux/amd64` and `linux/arm64` | The `Dockerfile` builds it on a distroless nonroot base, and the same workflow publishes it. `0.1.0-alpha.1`, `0.1.0-alpha.2` and `0.1.0-alpha.3` are published, and a request without credentials listed exactly those tags on 2026-12-23, with no `latest` tag. For `0.1.0-alpha.1` it also read the manifest. The manifest is an index with an image for each platform and an attestation manifest for each image, whose content was not read. The amd64 image is about 11 MB and ran with its default command on a Docker host: `sysora doctor` passed and the health check reported healthy. The arm64 image has not been run. The `image` job took 14.5 minutes, 13.9 of them in the build step, where the arm64 half is compiled under QEMU emulation, the likely reason. The native build of each tarball took about one minute. From `0.1.0-alpha.3` the image holds the `sysora-trained` pack in `/usr/share/sysora/models`. An amd64 build of it, made with Docker 29 in a virtual machine, listed and verified the three models, `sysora doctor` reported them loaded and the agent loaded them at start. The arm64 image with the pack has not been built. |
| systemd unit | `deploy/systemd/sysora.service`, in the tarball. |
| Kubernetes DaemonSet | `deploy/kubernetes/`, in the repository only. |
| Example configurations | `deploy/config/sysora.toml` and `deploy/kubernetes/sysora.toml`. |
| npm packages `sysora`, `@sysora/cli-linux-x64` and `@sysora/cli-linux-arm64` | `packages/npm` holds the launcher, the script that stages the packages from the release tarballs, the script that publishes them and their tests, which run in CI. The `npm` job of the release workflow publishes after an approval, once the repository variable `NPM_PUBLISH` is `true`. The build script and a dry run of the publish script ran on the tarballs of `v0.1.0-alpha.1`, and the staged launcher and x86_64 package, installed offline from local tarballs, ran `sysora version` and `sysora doctor`. A maintainer then published the three packages by hand on 2026-12-14, and the registry serves the checksums of the staged packages. `npm install -g sysora@next` from the registry, with an empty npm cache and into a scratch prefix, ran `sysora version` and `sysora doctor` on Node 22.22.2 and on Node 24.24.0, on the x86_64 development host. The aarch64 package has not been installed on an arm64 host. From `0.1.0-alpha.3` the release workflow stages the `sysora-trained` pack in both platform packages, where the command line finds it next to the binary ([ADR 0021](adr/0021-model-pack-next-to-the-binary.md)). A rehearsal of that build used local stand-ins for the two tarballs and the static x86_64 binary of `af0ed9b`. With `--models models/sysora-trained`, the build staged the pack into both platform packages, the dry run of the publish script listed its five files in each, and, with the launcher and the x86_64 package installed offline from local tarballs, `sysora models list` and `sysora doctor` loaded the three models with an empty home and no configuration. The aarch64 package was staged and not run, and no package with a pack has been published. The `npm` job has not run. |
| Signed releases and signed artifacts | Written in the release workflow (Sigstore signatures, build provenance and an SPDX bill of materials), and unverified because no tag has run those steps. Until one does, the published releases carry SHA-256 files only, and a checksum detects a damaged download and not a tampered one. See [Verifying a release](#verifying-a-release). |
| Model weights | The pack `sysora-trained` in `models/sysora-trained`, three Nano models of 69 KiB in all, licensed Apache-2.0. From `v0.1.0-alpha.3` the release tarballs, the container image and the npm platform packages carry it ([its card](../models/sysora-trained/README.md)). |
| `sysora models pull` | Built. It fetches a pack from a source that you name and pin (`hf:owner/name`, an https base URL, a directory or an archive) and installs it only after the signature or the manifest digest and every hash verify. A remote source needs the `registry-http` feature, which the releases do not have, and it was never run against a real registry. The pack that releases ship is signed by the project key, and a pack signed by another key needs that key in `trust.keys` or `--trusted-key`. |
| Hub image | `Dockerfile.hub` builds `sysora` with the `hub` feature into a distroless nonroot image, and `deploy/hub/` holds a systemd unit and Kubernetes manifests. The image has not been built here, the release workflow does not build or publish it, and none of the files was run on a real host or cluster. |
| Lab image | Conceptual |

[Deployment](deployment.md) explains how to install and run what exists.

## License

**Apache-2.0** for Sysora's own code and documentation, with the standard text in [LICENSE](../LICENSE) ([ADR 0005](adr/0005-single-monorepo-under-apache-2-0.md)). Dependency, model and dataset licenses are separate: they are reviewed on their own and must be preserved and attributed. Weights that Sysora trains from scratch are Apache-2.0 as well, as those of `sysora-trained` are, a derivative of a third-party model keeps the upstream terms ([third-party-models.md](third-party-models.md)), and dataset licenses are not decided yet.

## What you install and what you connect

Conceptual. This is the target install. In v0.1 the binary is the agent and the command line without a Hub, packaging is a tarball, an image, a unit file and npm, and the weights that ship are the three Nano models of `sysora-trained`.

The install includes every model except one. You install once, the agent works offline on the first start, and the only model-related setup is connecting the large model, the Reasoner ([ADR 0006](adr/0006-ship-small-models-with-the-install.md)).

```mermaid
flowchart TD
  NPM["npm install -g sysora"] --> WRAP["Minimal JS wrapper<br/>(spawn, no shell)"]
  NPM --> BIN["Per-platform Rust binary<br/>agent, CLI, Hub"]
  NPM --> W12["Weights: Tier 1 Nano,<br/>Tier 2 Predictor"]
  NPM --> W3["Weights: Tier 3<br/>Embed, Verifier (Hub)"]

  subgraph BUNDLED["Included in the install: works offline from the first start"]
    T0["Tier 0 statistical detectors<br/>(code in the binary)"]
    T1["Tier 1 Nano micro-agents"]
    T2["Tier 2 Predictor"]
    T3["Tier 3 Embed, Verifier"]
  end

  BIN --> T0
  W12 --> T1
  W12 --> T2
  W3 --> T3

  subgraph CONNECT["You connect: the only model setup"]
    T4["Tier 4 Reasoner<br/>1.5B-4B, 1-3 GB at Q4"]
  end

  CFG["Hub setting:<br/>models.reasoner"] -. "optional" .-> T4
  PULL["sysora models pull reasoner-4b<br/>(explicit, pinned revision, hash check)"] -. "optional" .-> T4
```

Installing the package never downloads heavy models and never installs a privileged service. The small models are files inside the packages, not the result of an install script. Model tiers are explained in [models.md](models.md#model-tiers-what-runs-where).

## First run

In the repository, installing, setting up, checking a host, and starting and stopping the agent in the background exist. The npm package `0.1.0-alpha.1` has the install and the checks. While every version is a pre-release, ask npm for the `next` tag:

```console
$ npm install -g sysora@next
$ sysora version
$ sysora doctor
```

npm runs no install script and downloads nothing beyond the packages, so nothing is set up at install time. In a build of the repository the setup is a command: `sysora init` asks a few questions and writes a configuration file, and `sysora` alone on a terminal, before any configuration file exists, opens a menu that offers the same setup. It offers only the settings that the agent reads today, see [cli.md](cli.md#init). `0.1.0-alpha.1`, the only version on npm before `0.1.0-alpha.3`, has neither `init` nor the menu, and it has none of `agent start`, `agent stop`, `stop`, `incidents`, `diagnose` and `models install`. A build from source has all of them. `sysora agent start` runs the agent in the background as the current user, and `sysora stop` stops it, see [cli.md](cli.md#agent-start). Under a service manager the unit starts the agent instead, see [Deployment](deployment.md#bare-metal-or-vm-with-systemd).

Conceptual. The first run is meant to end with an agent that already has its small models, because they ship in the package:

```bash
npm install -g sysora
sysora init
sysora agent start
sysora doctor
```

The agent starts with tiers 0 to 2 loaded and needs no download and no network. `sysora doctor` reports the loaded models and `reasoner: not configured`. That is enough to observe, detect and predict. Natural-language diagnosis needs the Reasoner. One part is not true yet: `doctor` has no line for a Reasoner.

From a build from source, what works today is:

```console
$ cargo build --release --locked -p sysora-cli
$ target/release/sysora init
$ target/release/sysora doctor
$ target/release/sysora agent start
$ target/release/sysora status
$ target/release/sysora stop
```

`sysora run` runs the agent in the foreground instead. `sysora diagnose` runs a short check without an agent, and `sysora incidents` lists the incidents that an agent wrote. From `0.1.0-alpha.3` the agent also starts the three Nano models of `sysora-trained` when its install carries the pack, and a build from source starts with tier 0 only. `sysora doctor` reports the model pack in a `models` line and has no line for a Reasoner. It needs no download and no network. See the [README](../README.md#quick-start) and [Deployment](deployment.md).

## Connecting the Reasoner

Built behind the `reasoner` Cargo feature, and never run against a real model. The Reasoner is the command `sysora reason`. It reads one case file, asks a language model for a diagnosis and checks every claim of the answer in code, see [Investigation](investigation.md#the-reasoner). The released binaries, the container image and the npm packages are built without the feature, so today you build it: `cargo build --release --locked -p sysora-cli --features reasoner`.

The Reasoner is optional and is the only model you set up. It never runs inside the host agent, which does not link the harness, a provider or the Reasoner, and a test checks that. The project publishes no Reasoner weights, so you bring the model. Connecting it is two steps: add a provider to `providers.toml`, then bind the role `reasoner` to it.

```mermaid
flowchart TD
  Q{"Do you want natural-language<br/>diagnosis?"}
  Q -- no --> N["Leave the role unbound.<br/>Everything else keeps working."]
  Q -- yes --> W{"Where will the model run?"}
  W -- "On this host" --> L["gguf provider: Sysora supervises<br/>llama-server on a loopback port"]
  W -- "On a server you run" --> E["openai or ollama provider<br/>(class local or private)"]
  W -- "At a third-party provider" --> X["openai, anthropic or bedrock provider<br/>(class external)"]
  L --> B["Bind the role:<br/>sysora config agent set reasoner"]
  E --> B
  X --> B
```

| Option | What you do | Where incident evidence goes |
|---|---|---|
| **Not configured** (default) | Nothing. The host agent and its models use no language model, and `sysora reason` stops with exit code 1 and sends nothing. | Nowhere |
| **A model on this host** | Add a `gguf` provider with the `llama-server` binary and a GGUF file that you downloaded. Sysora pins the SHA-256 of the file and starts the server as a supervised child on a loopback port. Memory and speed depend on the model you pick, and none was measured with a real model. | Stays on the host |
| **A server you run** | Add an `openai` provider, for a server that speaks the OpenAI chat protocol such as the `llama-server` of llama.cpp, or an `ollama` provider, with `class = "local"` or `"private"`. | Stays on your network if the server does |
| **An external API** | Add an `openai`, `anthropic` or `bedrock` provider with `class = "external"` and a credential reference. | **Leaves your network.** The context is cleaned, redacted and fenced first, and the egress gate lets through only what the class allows, which is the least for an external one ([ADR 0015](adr/0015-model-providers-data-classes-and-egress.md)). Read the provider's terms. |

For a local model, the commands are:

```console
$ sysora config provider add local --kind gguf --class local --model qwen-small \
    --binary /usr/local/bin/llama-server --model-file /var/lib/sysora/models/qwen-small.gguf
$ sysora config agent set reasoner --provider local
$ sysora provider test local
$ sysora audit init
$ sysora reason CASE --dry-run
$ sysora reason CASE
```

`sysora config provider add` computes the digest of the model file when `--model-sha256` is missing. `provider test` talks to the provider. `audit init` creates the audit chain that every tool call of the Reasoner is recorded in, and prints its root key once, so copy that key somewhere the host cannot write. `--dry-run` builds the context, prints what would be sent and contacts nothing. `CASE` is a case file or the id of an incident that the agent investigated, see [`reason`](cli.md#reason). The same settings by hand:

```toml
[providers.local]
kind = "gguf"
class = "local"
model = "qwen-small"
binary = "/usr/local/bin/llama-server"
model_file = "/var/lib/sysora/models/qwen-small.gguf"
model_sha256 = "<64 hexadecimal digits>"

[agents.reasoner]
provider = "local"
max_input_tokens = 12000
max_output_tokens = 1500
session_tokens = 80000
```

A key is a reference, `env:NAME`, `file:/path` or `credential:NAME`, and a literal key is refused. Every key is in [Configuration](configuration.md#the-providers-file), and the budgets of the role are in [The `reasoner` role](configuration.md#the-reasoner-role).

Conceptual: a Reasoner that a Hub hosts and serves to its agents, a pack that `sysora models pull reasoner-4b` fetches, and published weights for it. None exists. `models pull` fetches only a pack that you name and pin, and no registry holds a Reasoner. With the `hub` feature, `sysora reason` can fetch the case file of an incident from a Hub, and the Hub itself calls no model.

**Verify.** The tests of `sysora reason` and of the providers use a local server that the test starts. Nothing was run against a real hosted provider or a real model.

The agent has its own configuration, and the host model budget in it is real. A `[reasoner]` table is not accepted by the agent, which refuses keys it does not know:

```toml
[models]
enabled = true
dir = "/usr/share/sysora/models"
memory_budget_mb = 100
```

The agent keys are in [Configuration](configuration.md#models). The earlier sketch of this page used YAML and the key `host_budget_mb`. The implemented format is TOML ([ADR 0009](adr/0009-toml-configuration.md)), and the key is `memory_budget_mb`.

## Binaries and npm

- Linux **x86_64** and **ARM64**. The release workflow builds both as static musl binaries. It ran for `v0.1.0-alpha.1`, and each binary ran `sysora version` on a runner of its own architecture.
- The npm packages are `sysora`, a Node launcher, and one package with the binary for each platform, `@sysora/cli-linux-x64` and `@sysora/cli-linux-arm64`. The launcher lists the platform packages as optional dependencies pinned to its own version, so npm installs only the one that matches the host. The launcher forwards its arguments to the binary **without a shell**, forwards SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGUSR1, SIGUSR2 and SIGALRM, and exits with the status of the binary ([`packages/npm`](../packages/npm/README.md)). It is meant for interactive use and CI. A service runs the native binary, because the launcher stays resident (about 44 MiB) and Node does not start under the `MemoryDenyWriteExecute=yes` of the hardened unit.
- No package runs an install script or downloads anything. Installing with `--omit=optional` leaves no binary, and the launcher says so. On another operating system npm refuses the install with `EBADPLATFORM`, because the launcher package is limited to `linux`.
- `packages/npm/scripts/build.js` stages the packages from the release tarballs. It refuses a checksum mismatch, a missing artifact and a binary that is not a 64-bit ELF executable for the platform or that asks for a program interpreter, and it records the SHA-256 of each binary in the manifest. With `--models <directory>` it also stages a verified model pack in `share/sysora/models` of each platform package ([ADR 0021](adr/0021-model-pack-next-to-the-binary.md)). `packages/npm/scripts/publish.js` first checks that the staged packages, and the model files in them, are the ones in the manifest, with the digests that the build recorded, and then publishes the platform packages first, waits until the registry serves each one, and skips what is already published. A version with a hyphen is published under the dist-tag `next`.
- The workflow now signs each tarball with Sigstore, attests the build provenance of the tarballs and of the image digest, signs the image and attaches an SPDX software bill of materials, see [Verifying a release](#verifying-a-release). These steps were written on 2026-12-18 and **no tag has run them**. The releases published so far, up to `v0.1.0-alpha.3`, carry SHA-256 files only. Conceptual: the SDK package.
- The names `sysora`, `@sysora/cli-linux-x64` and `@sysora/cli-linux-arm64` returned 404 from the registry on 2026-12-14, before the first publication ([naming](naming.md)).

### The `intelligence` feature

`sysora-cli` has a non-default Cargo feature, `intelligence`, that adds `sysora config provider`, `sysora config agent` and `sysora provider test` and the offer in `sysora init` ([cli.md](cli.md#model-providers)). The release tarballs, the container image and the npm packages are built without it, so the binary that runs on a monitored host does not link a TLS stack or a provider. A build with `cargo build --release -p sysora-cli --features intelligence` was 7,885,008 bytes against 4,507,320 without it, as [ADR 0032](adr/0032-thin-adapters-on-one-http-client.md) records. A release artifact that includes the feature is **Conceptual**.

The release workflow and the `Dockerfile` build `sysora-cli` with no optional feature, and `Dockerfile.hub` turns on `hub` alone. So the other optional features of `sysora-cli` (`code`, `sandbox`, `mcp`, `harness`, `reasoner`, `coder`, `uplink`, `hub`, `notify`, `otel`, `registry-http` and `sign`) are off in every release artifact too, and a build from source turns each on with `--features`.

## Verifying a release

For a release that was made by the workflow of this repository after it gained the `attest` job. **Verify:** none of these commands has run against a real release. The identity is the workflow file at the tag, and the issuer is GitHub Actions. The releases up to `v0.1.0-alpha.3` were made before that job existed and carry the SHA-256 files only, so for them the checksum is all there is to check, and the npm packages of `0.1.0-alpha.1` to `0.1.0-alpha.3` were published by hand, without a provenance statement.

```bash
version=<version>
file=sysora-v${version}-x86_64-unknown-linux-musl.tar.gz
sha256sum --check "${file}.sha256"
cosign verify-blob "${file}" --bundle "${file}.sigstore.json" \
  --certificate-identity "https://github.com/cspatric/sysora/.github/workflows/release.yml@refs/tags/v<version>" \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
gh attestation verify "${file}" --repo cspatric/sysora
cosign verify "ghcr.io/cspatric/sysora@sha256:<digest>" \
  --certificate-identity "https://github.com/cspatric/sysora/.github/workflows/release.yml@refs/tags/v<version>" \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
gh attestation verify "oci://ghcr.io/cspatric/sysora@sha256:<digest>" --repo cspatric/sysora
```

`sha256sum` shows that the download is whole, and nothing more: the checksum file is on the same release page as the tarball, so whoever could replace one could replace the other. `cosign verify-blob` and `gh attestation verify` show that the tarball was built by `release.yml` of this repository at a tag, which a copy placed on the release page by someone else cannot show. The software bill of materials is `sysora-sbom.spdx.json` and is signed in the same way. Model packs have their own signature, see [ADR 0043](adr/0043-distribution-trust.md). `sysora models verify` checks it against the project key that every build carries, and ends with `signature ok       key 9d99c37a9d7e5069` for the pack of a release that has `manifest.toml.sig`. The releases made before that file was added carry the pack unsigned. Signing is described in [Releasing](releasing.md#signing-the-model-pack).

## Publishing to npm

A maintainer published every version so far by hand. On 2026-12-22 the registry held `0.1.0-alpha.1` to `0.1.0-alpha.3` of `@sysora/cli-linux-x64`, and `0.1.0-alpha.1` only of `sysora` and `@sysora/cli-linux-arm64`, so `npm install -g sysora@next` installed `0.1.0-alpha.1` until the other two have `0.1.0-alpha.3`. The path through CI has not run. The steps below follow npm's documentation as read on 2026-12-14. npm changed its rules for tokens, two-factor authentication and staged publishing several times in 2025 and 2026, so compare each screen with the current documentation. Verify every step that mentions an npm setting.

**Once, by the maintainer**

1. An npm account with a verified e-mail and two-factor authentication. npm asks for a security key or a passkey. Keep the default mode, which also asks for the second factor when publishing, and keep the recovery codes offline, because signing in with one puts a hold on publishing.
2. An npm organization named `sysora`. It owns the `@sysora/` scope and is free for public packages.
3. The trademark search that [naming](naming.md#trademarks) recommends before the first release.
4. Node 24 on the machine that publishes by hand. Its npm is version 11.15 or newer, which is what `npm trust` and the sign-in flow need. Node 22 ships an older npm.

**The first version is published by hand.** npm configures a trusted publisher only for a package that already exists, so the three packages get their first version from the maintainer's terminal, with the second factor. The input is the release tarballs, so the binaries are the ones that CI built and checksummed.

1. Set `version` in the `[workspace.package]` table of `Cargo.toml` and run `cargo update --workspace`, so that `Cargo.lock` follows, and set the image `newTag` in `deploy/kubernetes/kustomization.yaml` to the same version. The release workflow refuses a tag that differs from the version and builds with `--locked`. Merge to `main` with CI green and push the tag `v<version>`. The `npm` job is skipped while the repository variable `NPM_PUBLISH` is not `true`. The `image` job runs beside the `release` job and does not hold it back: when the image fails, the GitHub release and its tarballs still exist, and the failed job can be run again by itself. For `0.1.0-alpha.1` this step is done.
2. Download the two tarballs and their `.sha256` files from the GitHub release into an empty directory.
3. Stage the packages from a checkout of the tag `v<version>`, so that `--models` copies the pack of that version into both platform packages, as the `npm` job does. Without `--models` they carry no pack:

   ```bash
   node packages/npm/scripts/build.js --version <version> --artifacts <downloads> \
     --models models/sysora-trained --out <staged>
   ```

4. Sign in with `npm login` and publish. Provenance exists only for publications made by GitHub Actions, so this first version has none:

   ```bash
   node packages/npm/scripts/publish.js --manifest <staged>/npm-manifest.json --no-provenance
   ```

5. Check the result: `npm view sysora@<version>`, install it in an empty directory, and run `sysora version`, `sysora doctor` and `sysora models list`, which shows the three models of `sysora-trained` from `0.1.0-alpha.3`.

For `0.1.0-alpha.1`, steps 2 to 5 are done.

**Then CI publishes the later versions**

1. On npmjs.com, add a trusted publisher in the settings of each of the three packages: GitHub Actions, owner `cspatric`, repository `sysora`, workflow file `release.yml`, environment `npm`. Allow publishing if npm offers a choice between publishing and staging. The workflow file name is case-sensitive, and npm expires a configuration that was never used.
2. In the repository settings, create the environment `npm`, require the maintainer as a reviewer, limit it to the tags `v*`, and set the repository variable `NPM_PUBLISH` to `true`. Do not store an npm token as a secret. With a single maintainer, leave the "Prevent self-review" option of the environment off, or nobody can approve the deployment (**Verify** the option in the current GitHub settings).
3. For each later version, bump, merge and tag. After the release job, the `npm` job waits for the approval of the environment, stages the packages from the release artifacts and publishes them with provenance.
4. After the first publication made by CI, set each package to require two-factor authentication and disallow tokens. Trusted publishing keeps working.

**Limits**

- `publish.js` passes `--tag` on every publication, as npm 11 requires for a prerelease. The registry pointed `latest` at the first version of each of the three packages as well as `next`, so `npm install sysora` installs the pre-release until a stable version exists, and a later pre-release moves only `next`. Ask for `sysora@next` to get the newest one.
- While npm processes a new package, the registry already serves a record for its name with a placeholder version, `0.0.0-stage`, which stays in the version list. A request for the name succeeds before the version exists, so ask for `<name>@<version>`. The first package of `0.1.0-alpha.1` was served about two minutes after the upload.
- The registry metadata of a version lists the e-mail address of the account that published it, so the address is public from the first publication.
- A request for a tarball that is not served yet can be cached as a 404 by the CDN for five minutes (`cache-control: public, max-age=300` was on the response). An install that fails with a 404 right after a publication works when it is repeated a few minutes later.
- npm scans a new package before it serves it, which can take minutes. `publish.js` waits for each package before it publishes the next, so the launcher never goes live ahead of its binaries. The wait is 900 seconds per package unless `--wait` says otherwise, so that three packages fit in the 60 minute limit of the job. A package that is still not served after that stops the release, and running the job again skips what is already published.
- A published version number is never reused. A version can be unpublished within 72 hours if nothing depends on it, and only deprecated after that.
- If a job fails after it published some packages, run it again: what is already on the registry is skipped.

## Installation safety

- `npm install` must **not** download heavy models or install a privileged service. The small models are files inside the packages, and no install script fetches anything.
- Bundled weights come with a manifest of hashes. The agent verifies them when it loads a model and does not load one that fails the check.
- Anything that is pulled (the Reasoner, optional larger or third-party models) is downloaded **explicitly**, from a **pinned revision**, with hash/signature verification. `sysora models pull` does this for model packs, see [ADR 0043](adr/0043-distribution-trust.md).
- The guided setup is a command that the user runs, `sysora init`, and never an install script. [ADR 0019](adr/0019-interactive-setup-in-the-cli.md) proposes it.
- The user authorizes a systemd installation, which uses a dedicated user. The unit in `deploy/systemd/sysora.service` uses `DynamicUser=yes`, a transient unprivileged user that systemd creates, and it grants no capability.
- Offline installation is supported: the small models need nothing beyond the packages, and a pulled model can be installed from a cache. Uninstall is clear. The v0.1 agent needs no network at all. [Deployment](deployment.md#uninstalling) lists what to remove.

Implemented in v0.1: the manifest of hashes and the digest check before a weight is read, `sysora models install`, which verifies a pack in a directory before it copies it, the memory budget, a read-only agent that opens no port, and no install script. Implemented on this branch: the signature of a pack manifest, with a project key that signs `sysora-trained`, and pinned `models pull` for packs, in a build with the `registry-http` option that the release binaries do not have. Conceptual: pulled language models and signed release artifacts.

## Features

The Hub code is behind cargo features of `sysora-cli`, so the default binary keeps its size and its dependency closure. The release tarballs and the agent image are built without them.

| Build | Stripped binary, x86_64 glibc | Growth over the default build |
|---|---:|---:|
| default | 4,661,240 B | none |
| `--features uplink` (the agent can send to a Hub) | 6,308,280 B | 1,647,040 B |
| `--features hub` (adds the Hub server, includes `uplink`) | 8,995,640 B | 4,334,400 B |

Measured once on 2026-12-18 on the development machine with the workspace release profile (thin LTO, one codegen unit, stripped), `cargo build --release -p sysora-cli`. They are not the musl release artifacts, and the default build was not compared with a build of the commit before the Hub work. How the growth splits between the transport, the spool and the redaction was not measured. A default build links none of this, starts no extra thread and opens no socket.

## Model weight sizes (estimates)

Weights only. Real RAM depends on context length and runtime.

| Model | Approx. size | In the install? |
|---|---|---|
| Nano micro-agents (ONNX) | 10–100 KB INT8, 40–400 KB FP32, each | Yes |
| Predictor (ONNX) | About 1 MB INT8 or 4 MB FP32 at ~1M parameters | Yes |
| Embed, Verifier (Hub) | Tens of MB at most | Yes, with the Hub |
| Reasoner 1.5B Q4 | ~1 GB | No |
| Reasoner 3B Q4 | ~2 GB | No |
| Reasoner 4B Q4 | ~2–3 GB | No |
| Reasoner 7B Q4 | ~4–5 GB | No |

The Hub is sized by measurement, not by these estimates.

A v0.1 pack stores FP32 weights in `safetensors` files, so the FP32 column applies. INT8 and ONNX are Conceptual.

## SDK and integrations

| Piece | State |
| --- | --- |
| `sysora-sdk` | Built. A Rust crate of the workspace, a typed, bounded and read-only client of the Hub read API, [ADR 0070](adr/0070-a-read-only-sdk-of-the-hub-read-api.md). It is not part of the release artifacts and the agent does not link it |
| `@sysora/sdk` | Built and tested, **not published**. The same client for Node.js 20 or later in [`packages/sdk`](../packages/sdk/README.md), with no dependency and hand-written types, [ADR 0072](adr/0072-the-npm-sdk-checks-the-pinned-hub-after-the-handshake.md). Its `package.json` is `private` at version `0.0.0`. Publishing is an action of a maintainer with the publishing key: the maintainer sets the version, removes `private` and publishes. The release workflow does not publish it. CI runs its tests on Node 20, 22 and 24 in the `npm` job |
| Console | Built. `sysora hub console`, a read-only web view of one tenant on loopback or a Unix socket, in the same binary as the Hub, see [the Console](console.md) |
| Webhooks, Slack, Teams and PagerDuty | Built as optional Hub notification channels, off by default, see [the Hub](hub.md#notifications). Email is not supported |

The SDKs read hosts, incidents and case files, and poll a change feed of incidents. They do not subscribe to predictions, stream, or speak gRPC: the Hub exposes no predictions and no series, and a stream or a gRPC interface is **Conceptual**. The SDKs **do not replicate models** in each process.
