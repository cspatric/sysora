# sysora-secret

Credential references and the value type that holds a credential, for the parts of Sysora that talk to model providers. A credential is a reference in a file and a `Secret` in memory, and nothing in between prints, serializes or logs it.

```rust
use sysora_secret::{Resolver, SecretRef};

let reference = SecretRef::parse("env:SYSORA_EXAMPLE_KEY")?;
let resolver = Resolver::new(|name| (name == "SYSORA_EXAMPLE_KEY").then(|| "sk-example-0123456789".into()), 1000);
let secret = resolver.resolve(&reference)?;

assert_eq!(format!("{secret:?}"), "Secret(<redacted>)");
assert!(secret.matches(b"sk-example-0123456789"));
# Ok::<(), Box<dyn std::error::Error>>(())
```

A `Secret` has no `Display` and no `Serialize`, so these do not compile:

```compile_fail,E0277
let secret = sysora_secret::Secret::from_text("sk-example-0123456789");
let _ = format!("{secret}");
```

```compile_fail,E0277
let secret = sysora_secret::Secret::from_text("sk-example-0123456789");
let _ = serde_json::to_string(&secret);
```

## References

A configuration file never holds a key. It holds a reference, and the key is read when it is used.

| Reference | Meaning |
| --- | --- |
| `env:NAME` | The environment variable `NAME` of the process that uses the key. |
| `file:/absolute/path` | A file. It is refused when the group or the world has any access to it, when another user owns it, when it is not a regular file, when it is larger than 8 KiB or when it has more than one line. A symbolic link is judged by the file it points to. |
| `credential:NAME` | The file `NAME` in the directory that systemd names in `CREDENTIALS_DIRECTORY`. It gets the same checks as `file:`, and the directory must be private to the user too. |

There is no reference that runs a command, and `keyring:` is not supported. Anything that is not one of the three forms is refused with an error that does not repeat the text, because a mistaken literal key would otherwise be printed.

A value is one token of visible ASCII. A space, a control character or a second line is refused, and the error names the reference and not the value. One final newline of a file is dropped.

## The value

| Piece | Behavior |
| --- | --- |
| `Secret` | `Debug` prints `Secret(<redacted>)`. No `Display`, no `Serialize`, no `Clone`. The bytes are zeroed when it is dropped, by the `zeroize` crate. Two secrets compare in constant time, by the `subtle` crate. `expose_bytes` and `expose_text` are the only ways to read the value, and a test in this crate lists the crates that may call them. |
| `Resolver` | Turns a reference into a `Secret` when it is used, so a rotated key is picked up. It takes a lookup function for the environment and the user id, so tests need no real environment. |
| `SecretStore` | Writes a secret that the setup received into a private directory: mode 0700 for the directory, mode 0600 for the file, a temporary file that is renamed over the target. It returns the `file:` reference to put in the configuration. |
| `Redactor` | Holds the values that a process knows and replaces them, and their base64, hexadecimal, percent-encoded and JSON-escaped forms, with `[redacted]` in any text that is about to be shown, logged or recorded. |
| `harden_process` | Turns core dumps off and makes the process undumpable, so another process of the same user cannot read the memory that holds a key. |

## What it does not do

- The environment of the process keeps its own copy of an `env:` value, and the HTTP stack that sends a key keeps copies in its buffers. Neither is zeroed.
- It does not store a secret in the operating system keyring and does not read the cloud credential chain of any provider.
- Redaction knows the values that were registered. It does not find a secret that nobody registered.
