# 0043. Distribution trust: signed packs and pinned pulls

- **Status:** Accepted for signed model packs and pinned pulls, with a project key since 2026-12-22, see [Update: the project key](#update-the-project-key). The signed release artifacts are decided but not verified, see [Release artifacts](#release-artifacts).
- **Date:** 2026-12-18
- **Deciders:** Sysora maintainers

## Context

The agent loads weight files that decide what it reports, so a pack that was swapped in transit or at rest is an attack on the host that runs it. The manifest of a pack lists the SHA-256 of every weight file and the agent checks them, but a hash in a manifest that arrives with the weights proves nothing about who made them. A command that fetches packs from the network adds a second risk: a moving name, a redirect, an archive that writes outside its directory, or a body that never ends. The base agent opens no port and has no network code, and that must stay true.

## Decision

We will sign the manifest and verify the signature before a pack is used.

- **One detached Ed25519 signature over the exact bytes of `manifest.toml`**, in `manifest.toml.sig` as 128 hexadecimal digits. The manifest already lists every file hash, so one signature covers the pack. Keys are written `ed25519:<64 hexadecimal digits>` and identified by the first 8 bytes of their SHA-256. The implementation is the `ed25519-compact` crate, which adds 29.7 KB to a test program (353,048 against 323,328 bytes) where `ed25519-dalek` 3 added 72 KB. It is checked against the RFC 8032 test vector and against signatures made by `openssl`.
- **Trust roots are pinned, never discovered.** The keyring is the keys built into the binary plus `trust.keys` of the operator. The built-in list was empty when this ADR was accepted, because no project signing key existed and the ADR did not invent one, and it holds the project key since 2026-12-22, see [Update: the project key](#update-the-project-key). A key rotates by listing the new key beside the old one. A pack never names the key that should be trusted.
- **Policy.** A signature that is present and does not verify is always refused. A pack with no signature loads unless `trust.require_signed_models` is set. `sysora models verify` and `models install` apply the same check, and the agent refuses a pack whose signature fails when it loads it.
- **`sysora models pull`** fetches from `hf:owner/name`, an `https` base URL, a directory or an archive. A remote source needs a pinned revision (a commit id or a version, never a branch or `latest`). Without a trusted signature a pull is accepted only with the SHA-256 of the manifest (`--allow-unsigned --manifest-sha256`), which pins the content, and that is refused when signatures are required. The manifest is fetched first, the sizes of all files are checked against the memory budget of the models before any weight is fetched, and the bounds are enforced again while the bytes stream. The pack is staged, verified, and installed with the atomic install and rollback of `models install`. A cache gives offline reuse and its entries are verified again when they are restored.
- **The network is an opt-in build.** The HTTP client lives behind the `http` feature of `sysora-registry`, and the `sysora` binary gets it only with `registry-http`, which is off. Redirects are not followed by the client. The fetcher follows at most 3, within the host of the source or an allowed host, never from `https` to `http` and never to a URL with user information. An archive is read by a strict reader that refuses links, devices, extended headers, absolute and `..` paths and duplicate names, and a decompressed stream is capped.

## Alternatives considered

- **Hashes only.** This is what existed. It does not say who produced the files. We keep it as the integrity layer and add the signature on top.
- **Sigstore or minisign for packs.** Sigstore needs a network call and a transparency log at verification time, which the base agent must not make. minisign is the same algorithm with a different file format and a tool the operator must have. A raw Ed25519 signature can be checked with `openssl`, which most hosts have.
- **A signature per weight file.** More files and more ways to forget one. The manifest already binds them.
- **A key listed in the pack, or fetched from the registry.** That moves the trust root into the thing being verified.
- **Following redirects with the library.** `ureq` follows them across hosts by default, so the fetcher turns that off and applies its own rules.
- **`ring` as the TLS provider.** Its provider interface is deprecated in the current `rustls`. We use the default `aws-lc-rs`, and the providers work in this repository must agree on one provider before both are in one binary.

## Consequences

- **Positive:** a pack that was altered, or signed by someone else, does not load. A pull cannot be redirected to another host without an operator flag, cannot write outside its staging directory, and cannot exceed the memory budget of the models. The base binary stays free of network code.
- **Negative:** the tarballs and the image do not carry the HTTP client, so a pull over the network needs a build with `registry-http`, which is 4,071,024 bytes larger (9,122,672 against 5,051,648 on `x86_64-unknown-linux-gnu`). The `musl` builds were not tried with it. The TLS stack adds licenses to the allowed list.
- **Follow-ups:** the project key and the signature of `sysora-trained` are done, see the update below. Pull from Hugging Face and from a real registry once and write down what needs `--allow-host`. **Verify.** The release artifacts are the remaining part of this ADR.

## Update: the project key

- **Date:** 2026-12-22.
- **What was done.** An Ed25519 key was made with `sysora models keygen`, its public half was written into `PROJECT_KEYS` (`ed25519:e7b29ec01bb40d7c575cd4f86d90eb08748e44b41063a4e84b558d02add5ebc7`, id `9d99c37a9d7e5069`), and `models/sysora-trained/manifest.toml` was signed with `sysora models sign`. The signature is `models/sysora-trained/manifest.toml.sig`. The tarballs, the image and the npm platform packages copy it from the first release made after this change.
- **Custody.** The private file stays on the maintainer's machine with mode 0600. It is not in the repository and not in a CI secret, so the release workflow can check the signature and cannot make one. A lost key cannot sign a new pack, and a leaked key lets its holder sign packs that every build with this key trusts. There is no revocation channel, because the agent makes no network call. A rotation is a release with the new key in `PROJECT_KEYS`, and a binary from before it keeps trusting only the old key and refuses a pack that is signed by the new one until the operator lists the new key in `trust.keys`.
- **What changed for an operator.** The keyring is never empty any more. A pack that carries a signature by a key that is neither built in nor in `trust.keys` is refused whatever `trust.require_signed_models` says, where it was accepted unchecked before. `sysora models verify` on the shipped pack prints `signature ok       key 9d99c37a9d7e5069` with no configuration. A pack with no signature still loads unless `require_signed_models` is set.
- **Guards.** `crates/trust/tests/project_pack.rs` fails when the manifest of the shipped pack is edited without a new signature. The release workflow runs `models verify` with `require_signed_models = true` on the pack in the repository and again on the copy that goes into each tarball, and the image build does the same on the copy that it installs. **Verify:** no tag has run those two steps.
- **Not done.** Signing happens only on the maintainer's machine, so a pack that a contributor retrains has to be signed by the maintainer before it can be merged. No hardware token holds the key.

## Release artifacts

Decided and written into `.github/workflows/release.yml`, **not verified**: no tag has run them.

- Every action in the release workflow is pinned to a commit. `ci.yml` and `nightly.yml` still use tags.
- Each tarball gets a keyless Sigstore signature (`cosign sign-blob`, one bundle per tarball) and a build provenance attestation. The image is signed by digest with `cosign sign` and has its own provenance attestation. An SPDX software bill of materials is generated from the repository and signed. The jobs that do this have `id-token: write` and `attestations: write` and nothing else is widened. The release waits for them.
- The identity that a verifier checks is the workflow file at the tag, `release.yml@refs/tags/v<version>`, with the GitHub Actions issuer. The commands are in [distribution.md](../distribution.md#verifying-a-release).
- The `npm` job keeps the `NPM_PUBLISH` gate and the environment approval, and checks before it publishes that npm is 11.5.1 or newer and that the job has an OIDC token. `publish.js` already asks for provenance.
- Why Sigstore keyless and not a project key: the workflow identity cannot be lost or leaked as a file. The cost is that verification needs the transparency log, which is acceptable for a person who downloads a release and is the reason the agent does not use it for model packs.

Not decided and not built: the set of crates that would be published to crates.io, their order and the owner steps. The workspace keeps `publish = false`, and [releasing.md](../releasing.md#publishing-to-cratesio) says that nothing was prepared.
