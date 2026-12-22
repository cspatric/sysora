# npm packages

The `sysora` command on npm is a small Node launcher plus one package with the native binary for each platform. No package runs an install script and none downloads anything: the binary travels inside the platform package that npm selects from `os` and `cpu`.

| Package | Content |
| --- | --- |
| `sysora` | The launcher (`bin/sysora.js`), with the platform packages as optional dependencies pinned to its own version |
| `@sysora/cli-linux-x64` | The static `x86_64-unknown-linux-musl` binary, and the model pack when the build is given one |
| `@sysora/cli-linux-arm64` | The static `aarch64-unknown-linux-musl` binary, and the model pack when the build is given one |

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
node packages/npm/scripts/build.js --version 0.1.0-alpha.3 --artifacts dist --out dist/npm
```

The build reads each tarball once, checks the checksum on those bytes and extracts only the `sysora` member, without owner or mode. It refuses a tarball that does not match its checksum or reaches the binary through a link, a binary that is not a 64-bit little-endian ELF executable for the platform or that asks for a program interpreter, a missing artifact, an output directory that is not empty and a version that is not plain semantic versioning. The interpreter check stops a dynamically linked build, but it does not prove that a binary is fully static: a shared object without an interpreter would pass. The release job builds for the musl targets and runs the result. The build writes `dist/npm/npm-manifest.json`, which lists the packages in publish order and records the SHA-256 of each binary.

`--models <directory>` adds a model pack to every platform package, in `share/sysora/models`, where the binary looks for a pack when its configuration leaves `models.dir` at a default that does not exist ([ADR 0021](../../docs/adr/0021-model-pack-next-to-the-binary.md)). The directory holds the `manifest.toml` that `sysora-ml train` writes and the weight files it lists, and may hold a `NOTICE` with attributions, which is copied too. Nothing else is copied. Before it stages anything, the build refuses a manifest that lists no model, a weight file whose name is not a plain file name, a missing weight file, one that is a link and one whose SHA-256 differs from the manifest. Each platform package then lists `share` in its `files`, and `npm-manifest.json` records the path and SHA-256 of every staged model file, which `publish.js` checks again before it publishes.

```bash
node packages/npm/scripts/build.js --version 0.1.0-alpha.3 --artifacts dist --out dist/npm --models models/sysora-trained
```

Rehearse the publication without touching the registry:

```bash
node packages/npm/scripts/publish.js --manifest dist/npm/npm-manifest.json --dry-run --no-provenance
```

Before it publishes anything, a dry run included, `publish.js` checks the staged tree against the manifest. The manifest must list the launcher and the platform packages of this project once each, with one version and the launcher last. Every directory must resolve inside the directory of the manifest, even through links. Every `package.json` must carry the listed name and version, and every platform binary must be a regular file with the SHA-256 that the build recorded. After each publication the script waits for the registry to serve the package, for 900 seconds by default (`--wait`), and retries registry errors within that time.

The first version is published by hand with the same script, because npm configures a trusted publisher only for a package that already exists. `0.1.0-alpha.1` was published that way on 2026-12-14. Later versions are meant to be published by the release workflow, after a manual approval. That has not run yet: `@sysora/cli-linux-x64` of `0.1.0-alpha.2` and `0.1.0-alpha.3` was published by hand too. [Distribution](../../docs/distribution.md#publishing-to-npm) lists what the maintainer sets up first.

## Behavior of the launcher

- It forwards its arguments to the binary without a shell, and exits with the status of the binary, or dies from the same signal. A binary that ends with SIGUSR1 gives the status 138 without raising the signal again, because an unhandled SIGUSR1 would start the Node inspector.
- It installs its signal handlers before it starts the binary and forwards SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGUSR1, SIGUSR2 and SIGALRM. A signal that cannot be delivered is reported on stderr and does not count as a failure to start.
- It stops with a message when the platform package is missing, when its version is not the launcher's own, when the binary is missing (status 127) and when the binary cannot be executed (status 126, with the usual causes: the mode, a `noexec` mount, SELinux or AppArmor).
- It is a Node process that stays resident next to the binary, about 44 MiB with Node 22.22.2. It starts the binary with default signal dispositions, so `nohup` does not protect the binary, and Node decodes the arguments as UTF-8. A service must run the native binary, because Node does not start under `MemoryDenyWriteExecute=yes`.
- The source package has `"os": ["linux"]`, so installing it on another operating system fails with `EBADPLATFORM`.
