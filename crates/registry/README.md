# sysora-registry

Pinned, size-bounded and signature-checked retrieval of model packs. Nothing is pulled implicitly and nothing that is pulled is executed: a pack is a manifest and weight files that `sysora-models` reads as data.

A pull has three steps. It stages the pack in a private directory, it applies the trust policy and the hashes there, and only then does the command line install it with the atomic copy of `sysora models install`. A failure at any step removes the staging directory and leaves the model directory as it was.

## Sources

| Source | Form | Revision |
| --- | --- | --- |
| Directory | a path to a directory with `manifest.toml` and the weight files | ignored |
| Archive | a path to a `.tar`, `.tar.gz` or `.tgz` | ignored |
| Base URL | `https://host/path`, the files are at `<url>/<revision>/<file>` | required |
| Hugging Face | `hf:owner/name`, the files are at `https://huggingface.co/owner/name/resolve/<revision>/<file>` | required |

A revision is pinned or it is refused: a commit id of 40 or 64 hexadecimal digits, or a version such as `1.2.3` or `v0.1.0-alpha.3`. Branch names, `latest`, `HEAD` and every other text fail, because a moving name would let the source change what the same command installs. `http` is accepted for loopback addresses only, and URLs with user information, a query, a fragment or dot segments are refused.

## Trust policy

The manifest lists the SHA-256 of every weight file, so one signature over the manifest covers the pack. The detached signature is `manifest.toml.sig`, checked by `sysora-trust` against the keys the operator trusts.

- A valid signature by a trusted key is accepted.
- An invalid signature is refused, whatever else is set.
- A pack with no signature, or with a signature and no trusted key, is refused unless the caller passes the SHA-256 of the manifest it expects (`--allow-unsigned` with `--manifest-sha256`). The digest pins the content: the manifest then pins every file.
- The signature and the policy are checked after the manifest and the signature are fetched and before any weight file is.

## Bounds

Every bound has a test. A file is limited to the memory budget of the models, `models.memory_budget_mb`, and so is the whole pack. The sizes announced by the source (`HEAD` for a remote source, the file size for a directory) are summed and compared with the budget before any weight file is written, and a source that does not announce a size is held to the same limits while it streams, which also catches a body that is longer than it announced. A body shorter than announced is a truncation error. The manifest is limited to 1 MiB, the signature file to 1 KiB, and a manifest may list at most 64 files whose names are plain file names.

An archive is read by a strict reader written for the purpose. It accepts regular files and directories only, in a flat layout or under one top directory. It refuses symbolic links, hard links, devices, extended headers, absolute paths, backslashes, `..` components, duplicate names, a wrong checksum, a missing end marker, more files than allowed and more bytes than the budget. A gzip stream is limited to the budget plus 1 MiB when it is decompressed, so a decompression bomb stops at the limit.

## The network

The `http` feature adds `HttpFetcher`, built on `ureq` with `rustls` and the platform independent root certificates. Without the feature the crate has no network code at all, and the base `sysora` binary is built without it. The fetcher does not follow redirects by itself: it follows at most 3, only to an absolute `https` URL or an absolute path, never from `https` to `http`, never with user information, and only to the host of the source or to a host the caller allowed. Hugging Face serves large files from another host, so a pull from `hf:` needs `--allow-host` for that host. Timeouts apply to the whole request, and the `User-Agent` is `sysora/<version>`.

## The cache

With a cache directory, a successful pull is stored under a key made of the source and the revision. A later pull of the same pair restores it and checks the signature policy and every hash again before it is used, and a cache entry that fails is discarded. `--offline` uses the cache only and fails with `NotCached` when there is none.

## Tests

The tests use fixture packs built on the fly, signed with test keys, and a mock HTTP server on a loopback port. They never reach a real network or a real registry: pulling from Hugging Face is **not verified**.
