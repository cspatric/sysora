# Releasing

How a version of Sysora gets from `main` to GitHub, `ghcr.io` and npm. It follows what the first release, `v0.1.0-alpha.1`, did, and it says which parts have not run yet.

A release has one version. The `version` in `[workspace.package]` of `Cargo.toml` is also the version of the tarballs, of the image tag and of the three npm packages. A version with a hyphen, such as `0.1.0-alpha.2`, is a pre-release: GitHub marks the release as one, and npm publishes it under the dist-tag `next`.

## What a release produces

| Artifact | Where | Made by |
| --- | --- | --- |
| A tarball and a `.sha256` file for `x86_64-unknown-linux-musl` and for `aarch64-unknown-linux-musl` | The GitHub release of the tag | The `build` and `release` jobs |
| The image `ghcr.io/cspatric/sysora:<version>` for `linux/amd64` and `linux/arm64` | `ghcr.io` | The `image` job |
| A Sigstore bundle `<tarball>.sigstore.json` for each tarball, an SPDX software bill of materials `sysora-sbom.spdx.json` and its bundle | The GitHub release of the tag | The new `attest` job (**Verify**, see below) |
| A build provenance attestation for each tarball and for the image digest | The GitHub attestation store, and `ghcr.io` for the image | The `attest` and `image` jobs (**Verify**) |
| A cosign signature of the image digest | `ghcr.io`, beside the image | The `image` job (**Verify**) |
| The packages `sysora`, `@sysora/cli-linux-x64` and `@sysora/cli-linux-arm64` | npm | The `npm` job, or a maintainer by hand |

In the first run, `verify` took 0.1 minutes, each native build about one minute, `release` 0.3 minutes and `image` 14.5 minutes, because the arm64 half is compiled under emulation. The workflow took 15.5 minutes, and the `npm` job was skipped.

## Steps

### 1. Prepare the version in a pull request

Branch `chore/release-<version>` from an up to date `main`, and make these changes, one commit for each:

1. Set `version` in `[workspace.package]` of `Cargo.toml`, then run `cargo update --workspace` so that `Cargo.lock` follows.
2. Cut `CHANGELOG.md`: rename `[Unreleased]` to `[<version>] - <date>`, put an empty `[Unreleased]` above it, and update the link references at the end of the file.
3. Update the places that describe the current version: the image `newTag` in `deploy/kubernetes/kustomization.yaml`, the status line and the install paragraphs of `README.md`, the tag in the container examples of `docs/deployment.md`, and the version in `docs/cli.md`. `grep -rn "<old version>" --exclude-dir=.git --exclude-dir=target .` lists the candidates. Leave the ones that describe a past release, which are in `docs/distribution.md`, the roadmap, the gap analysis, the changelog and the test literals.

CI runs formatting, clippy, the tests, the documentation build, the minimum Rust version, `cargo-deny`, the Python checks and the npm tests on the pull request. To see the same result before you push, run `make lint`, `make test`, `make doc` and `make deny` ([Make targets](../CONTRIBUTING.md#make-targets)). Merge when CI is green.

### 2. Tag

Wait for CI to pass on the merge commit in `main`, then tag that commit and push the tag:

```console
$ git switch main && git pull --ff-only
$ git tag -a v<version> -m "v<version>"
$ git push origin v<version>
```

The push starts the `release` workflow. Its first job, `verify`, fails when the tag differs from the version of `sysora-cli`, or when `Cargo.lock` disagrees with the manifests.

### 3. Watch the workflow

The order is `verify`, then `build` for both architectures, then `image` and `attest` side by side, then `release` after `build` and `attest`, then `npm`. The `attest` job checks the SHA-256 files, attests and signs the tarballs with a keyless Sigstore identity, and builds and signs the SBOM, and a failure of it stops the release because the release is meant to carry them. Each binary runs `sysora version` once on a runner of its own architecture before it is packaged.

- If `verify` or `build` fails, nothing is published, because every later job waits for them. Fix `main`, delete the tag with `git push --delete origin v<version>` and `git tag -d v<version>`, and tag again.
- The release does not wait for the image. If `image` fails, the GitHub release and its tarballs exist, and the failed job can be run again by itself.
- If `release` fails, run it again. It creates the release from the artifacts of `build`.

### 4. Publish to npm

The `npm` job runs only when the repository variable `NPM_PUBLISH` is `true`. It waits for the approval of the environment `npm`, stages the packages from the release tarballs and publishes them with a provenance statement. That needs the one-time setup in [Publishing to npm](distribution.md#publishing-to-npm). This path has not run yet, so **Verify** each screen against npm's current documentation.

Without that setup, publish by hand from the release tarballs, as the first version did. The commands are in the same section. `publish.js` waits for each package to be served before it publishes the next. The first package of `0.1.0-alpha.1` was served about two minutes after the upload, and npm asked for the second factor at that upload. While a package is processed, the registry already answers for its name with a placeholder version, `0.0.0-stage`, so an answer for the name does not show that the version is served: ask for `<name>@<version>`.

### 5. Check what was published

```console
$ sha256sum --check sysora-v<version>-x86_64-unknown-linux-musl.tar.gz.sha256
$ docker run --rm ghcr.io/cspatric/sysora:<version> version
$ docker run --rm ghcr.io/cspatric/sysora:<version> models list
$ npm view sysora@<version> version
```

Then install the launcher into an empty directory with `npm install sysora@next`, and run `./node_modules/.bin/sysora doctor` and `./node_modules/.bin/sysora models list` there. From `0.1.0-alpha.3` both `models list` show the three models of `sysora-trained`, and a list that says there is no pack means that the pack was left out of the image or of the platform packages. In a version whose packs carry `manifest.toml.sig`, `models verify` there also ends with `signature ok       key 9d99c37a9d7e5069`.

### 5a. Check the signatures and the provenance

The commands are in [Distribution](distribution.md#verifying-a-release). The jobs that make them were written on 2026-12-18 and checked only with `actionlint` and by reading the input names of each action at its pinned commit. No tag has run them, so everything in this step is **Verify** until the first release that does, and the first failure there is expected, not alarming. Run them on the tarballs and the image of the first tag that carries them before you tell anyone that releases are signed.

### 6. Record it

Update the documents that say what is published: the status lines of `README.md` and [Distribution](distribution.md), and the release item of the [roadmap](roadmap.md). If this is the first release that the `attest` job signed, run the commands of step 5a on it first, then replace the sentences that say nothing is signed in [Deployment](deployment.md), [Distribution](distribution.md#verifying-a-release) and `README.md` with what you saw, and drop the **Verify** labels of the commands that worked.

## Signing the model pack

`models/sysora-trained` carries `manifest.toml.sig`, the signature of its manifest by the project key `ed25519:e7b29ec01bb40d7c575cd4f86d90eb08748e44b41063a4e84b558d02add5ebc7`, id `9d99c37a9d7e5069`, which is written in `PROJECT_KEYS` of [`sysora-trust`](../crates/trust/README.md). The tarballs, the image and the npm platform packages copy the file. The release workflow then runs `sysora models verify` with `require_signed_models = true` on the pack in the repository and again on the copy that goes into each tarball, and the image build does the same on the copy that it installs, so a release without a valid signature stops there. **Verify:** no tag has run those two steps. The local equivalent is the test `crates/trust/tests/project_pack.rs`, which fails when the manifest and the signature disagree.

The private key is a file on the maintainer's machine, in no repository and in no CI secret. So the pack is signed by hand, once for each change of the manifest:

```console
$ cargo build --release -p sysora-cli --features sign
$ target/release/sysora models sign models/sysora-trained --key <private key file>
signed models/sysora-trained/manifest.toml with key 9d99c37a9d7e5069
```

Commit `manifest.toml` and `manifest.toml.sig` together. Any edit of the manifest, even a trailing newline, invalidates the signature. The `sign` feature is off in the release binaries, so the signer is built from the checkout.

**Rotating or losing the key.** `sysora models keygen --out <file>` makes a new key. Add its public key to `PROJECT_KEYS` beside the old one, sign the pack with the new key, and release. Remove the old key in a later release. A binary from before the rotation trusts only the old key and refuses a pack signed by the new one until its operator lists the new key in `trust.keys`, because the agent makes no network call and so has no revocation list. If the old key leaked, say so in the release notes of the version that replaces it. Back the file up offline: a lost key cannot sign, and the next release then needs a new key.

## Pinned actions

`release.yml` pins every action to a commit, with no tag in the file. The commits were the ones that the tags below pointed to on 2026-12-18, read with `git ls-remote`:

| Action | Tag read | Commit |
| --- | --- | --- |
| `actions/checkout` | `v7` | `3d3c42e5aac5ba805825da76410c181273ba90b1` |
| `actions/upload-artifact` | `v7` | `cf430e030ddbb5b0abf93d22962f4752f3646cd9` |
| `actions/download-artifact` | `v8` | `9000827ccba6bdab643e8b6fd33ac0654aef8333` |
| `actions/setup-node` | `v7` | `8fccf151e3ba8038c300f83b40c8fd1e94f9c5ce` |
| `actions/attest-build-provenance` | `v4` | `4d101475d8b20a2381f78447822ac1eab6504dd8` |
| `anchore/sbom-action` | `v0` | `e22c389904149dbc22b58101806040fa8d37a610` |
| `sigstore/cosign-installer` | `v4.1.4` | `881c63bd87e38389154debd8331404ce7ca8a3ab` |
| `docker/setup-qemu-action` | `v4` | `99012661954931238ded8c8b007157a8430204e1` |
| `docker/setup-buildx-action` | `v3` | `8d2750c68a42422c14e847fe6c8ac0403b4cbd6f` |
| `docker/login-action` | `v3` | `c94ce9fb468520275223c153574b00df6fe4bcc9` |
| `docker/metadata-action` | `v5` | `c299e40c65443455700f0fdfc63efafe5b349051` |
| `docker/build-push-action` | `v6` | `10e90e3645eae34f1e60eeb005ba3a3d33f178e8` |
| `softprops/action-gh-release` | `v3` | `76df9a0d4636bcedaa4271df5a97749b18adabf5` |
| `dtolnay/rust-toolchain` | branch `stable` | `e3de266d830a87de7ef0d2a8fd0427848d6e58f1`, with `toolchain: stable` |

To update one, resolve the new tag with `git ls-remote https://github.com/<owner>/<name>.git refs/tags/<tag>` (add `^{}` for an annotated tag), read its release notes, and replace the commit in the file. `ci.yml` and `nightly.yml` still use tags and are not pinned. The `attest` and `image` jobs ask for `id-token: write` and `attestations: write`, and the top level of the file keeps `contents: read`.

## Publishing to crates.io

Nothing is published to crates.io and no step here has been run. The question of which crates, and in which order, is open: the workspace sets `publish = false`, the crates have `0.1.0-alpha.3` versions, and most of them are internal. This is **not built**, see [ADR 0043](adr/0043-distribution-trust.md#release-artifacts).

## What cannot be undone

- A version number on npm is never reused. A version can be unpublished within 72 hours if nothing depends on it, and only deprecated after that.
- The metadata that the registry serves for a package includes the e-mail address of the account that published it. Choose the address that the account shows before the first publication of a package.
- A tag that has started a release has published files. Deleting the tag does not remove the image tag that the workflow pushed, and the GitHub release needs the same care, so check both and remove by hand what is wrong.
