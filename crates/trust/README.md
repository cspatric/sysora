# sysora-trust

Ed25519 trust roots and detached signature verification for what Sysora installs. The crate makes no network access. Its only file access is `check_pack`, which reads two small files of a pack directory.

- `PublicKey` is a key written as `ed25519:` and 64 hexadecimal digits. `KeyId` is the first 8 bytes of the SHA-256 of the key, shown as 16 digits, so a log line can name the key that verified something without printing the key.
- `Keyring` is a set of trusted keys. `verify(message, signature)` accepts the signature text of a `.sig` file, 128 hexadecimal digits of the 64 byte Ed25519 signature with optional surrounding whitespace, and returns the id of the key that verified it. A keyring with no key refuses everything with `NoKeys`.
- `check_pack(dir, keyring)` checks the detached signature of a pack: `manifest.toml.sig` over the exact bytes of `manifest.toml`. The manifest lists the SHA-256 of every weight file, so one signature covers the whole pack. The result is `Unsigned` (no signature file), `Unchecked` (a signature file and no trusted key), `Valid(key id)`, `Invalid(reason)` or `Unreadable(reason)`; both files are read with a size limit.
- `TrustSettings` is the `[trust]` table: `keys`, up to 16 keys the operator trusts, and `require_signed_models`. Unknown keys are rejected and every key is parsed at load.

```rust
use sysora_trust::{Keyring, PublicKey};

let key = PublicKey::parse("ed25519:d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")?;
let signature = "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b";

let keyring = Keyring::new(vec![key]);
assert_eq!(keyring.verify(b"", signature)?, key.id());
assert!(keyring.verify(b"changed", signature).is_err());
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Trust root and rotation

The keyring is the operator's `trust.keys` plus `PROJECT_KEYS`, which is empty in this release: the project has not published a signing key, and the crate never invents one. A key becomes trusted by being listed in the configuration. To rotate, list the new key beside the old one, publish packs signed with the new one, then remove the old one. A pack signed by a key that is not listed fails with `Untrusted`, and a pack with no signature file is not covered by this crate at all: whether that is acceptable is the choice `require_signed_models` makes.

The Ed25519 implementation is `ed25519-compact` with the `opt_size` feature. The test vector of RFC 8032 section 7.1, test 1, checks the verifier and, with the `sign` feature that only tests and tools enable, the signer. A signature made with `openssl pkeyutl -sign -rawin` over the same message verifies too, see the interoperability test.

## Size

Linking the verifier into a binary that did nothing else added 29.7 KB (353,048 against 323,328 bytes) in a measurement made while the crate was chosen. The measurement is of a throwaway program, not of the `sysora` binary.
