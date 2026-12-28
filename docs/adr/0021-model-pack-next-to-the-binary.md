# 0021. The model pack ships as files next to the binary

- **Status:** Proposed
- **Date:** 2026-12-16
- **Deciders:** Project owner

## Context

[ADR 0006](0006-ship-small-models-with-the-install.md) decided that the small models come with the install, and left open whether the weights are embedded in the binary or shipped as files next to it. The agent reads a pack from `models.dir`, `/usr/share/sysora/models` by default. An npm install writes nothing outside `node_modules`: no package runs an install script, so nothing copies a pack to `/usr/share`. A pack inside a package is therefore invisible to the agent unless every user writes `models.dir` in a configuration file. The release tarballs and the container image have the same gap.

Facts that bear on the choice:

- The loader already verifies a pack from files: the manifest, the SHA-256 of every weight file, the interval and the memory budget. `sysora models list`, `verify` and `install` work on a directory.
- npm installs only the platform package that matches the host, so weights inside each platform package are downloaded once per install, and stored once per platform on the registry.
- A binary started by the launcher, by a service or by hand knows its own path through `/proc/self/exe`, which resolves links.

## Decision

We will ship the pack as files in `share/sysora/models` under the prefix of the binary, that is next to the `bin` directory that holds it. When the configuration leaves `models.dir` at its default and that default does not exist, the command line uses `<prefix of the executable>/share/sysora/models` if it holds a `manifest.toml`. A configured `models.dir` is never replaced, and an existing default always wins.

## Alternatives considered

- **Embed the weights in the binary** — one file and nothing to find, but every model change needs a new binary, the Lab cannot swap a pack without a rebuild, `models list` and `verify` would need a second code path, and the binary of every platform grows by the size of the pack.
- **A separate `@sysora/models` package** — one copy on the registry, but the launcher would have to find it and pass its path to the binary, and a pack and a binary of different versions could meet. The pack is small enough that one copy per platform package costs little.
- **An environment variable set by the launcher** — works only through the launcher, and a service that runs the native binary, which [the npm README](../../packages/npm/README.md#behavior-of-the-launcher) recommends, would not see it.

## Consequences

- **Positive:** an npm install and a prefix install under `/usr/local`, with the binary in `bin` and the pack in `share`, load their pack with no configuration. A release tarball holds the binary at its top level, so its pack is installed with `sysora models install share/sysora/models`. The digest check and the budget apply as for any other pack. The rule is in the command line, so `init`, `run`, `replay`, `doctor`, `diagnose`, `models list` and `config show` all see the same directory.
- **Negative:** where the pack comes from depends on where the binary is, which a reader of the configuration alone cannot see. `config show` and `doctor` print the directory in use. A pack in `/usr/share/sysora/models` hides the bundled one, which is the intent but can surprise.
- **Exception to ADR 0005:** the pack that ships is committed in `models/sysora-trained`, 69 KiB in all, where [ADR 0005](0005-single-monorepo-under-apache-2-0.md) puts model weights in a registry or in release storage. The release workflow and the image build copy it from the tagged commit and check its digests with the binary they have built, so a release has no second source to keep in step. Accepting this ADR accepts that exception for a pack of this size. Larger packs and datasets stay out of git.
- **Follow-ups:** the npm build copies a pack into each platform package, the release tarball and the container image carry the same directory, and the signature of the manifest, `manifest.toml.sig` of [ADR 0043](0043-distribution-trust.md), is copied with it.
