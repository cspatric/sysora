# npm packages

The `sysora` command on npm is a small Node launcher plus one package with the native binary for each platform. No package runs an install script and none downloads anything: the binary travels inside the platform package that npm selects from `os` and `cpu`.

| Package | Content |
| --- | --- |
| `sysora` | The launcher (`bin/sysora.js`), with the platform packages as optional dependencies pinned to its own version |
| `@sysora/cli-linux-x64` | The static `x86_64-unknown-linux-musl` binary |
| `@sysora/cli-linux-arm64` | The static `aarch64-unknown-linux-musl` binary |

## Layout

| Path | Role |
| --- | --- |
| `sysora/` | Source of the launcher package. It is marked private, so it cannot be published from here |
| `scripts/build.js` | Stages the publishable packages from the release tarballs |
| `scripts/publish.js` | Publishes the staged packages, platform packages first |
| `test/` | `node:test` suites. They need Node 20 or later and no dependencies |

## Commands

Run the tests from the repository root:

```bash
node --test packages/npm/test/*.test.js
```

Stage the packages from a directory that holds the release tarballs and their `.sha256` files, named as the release workflow names them (`sysora-v<version>-<target>.tar.gz`):

```bash
node packages/npm/scripts/build.js --version 0.1.0-alpha.1 --artifacts dist --out dist/npm
```

The build refuses a tarball that does not match its checksum, a binary that is not a 64-bit little-endian ELF executable for the platform, a missing artifact, an output directory that is not empty and a version that is not plain semantic versioning. It writes `dist/npm/npm-manifest.json`, which lists the packages in publish order.

Rehearse the publication without touching the registry:

```bash
node packages/npm/scripts/publish.js --manifest dist/npm/npm-manifest.json --dry-run --no-provenance
```

The first version is published by hand with the same script, because npm configures a trusted publisher only for a package that already exists. Later versions are published by the release workflow, after a manual approval. [Distribution](../../docs/distribution.md#publishing-to-npm) lists what the maintainer sets up first.

## Behavior of the launcher

- It forwards its arguments to the binary without a shell, forwards SIGINT, SIGTERM, SIGHUP and SIGQUIT, and exits with the status of the binary, or dies from the same signal.
- It stops with a message when the platform package is missing, when its version is not the launcher's own, when the binary is missing (status 127) and when the binary is not executable (status 126).
- The source package has `"os": ["linux"]`, so installing it on another operating system fails with `EBADPLATFORM`.
