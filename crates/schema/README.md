# sysora-schema

The JSON Schema of the Sysora configuration file. It is generated from the Rust types of `sysora-agent` with `schemars`, committed as `schema/sysora-config.schema.json`, and embedded in the `sysora` binary, which prints it with `sysora config schema`.

The types carry the derive only when their crate is built with the `schema` feature, so the agent and the binary do not depend on `schemars`. This crate turns the feature on through its own `generate` feature.

```toml
#:schema https://raw.githubusercontent.com/cspatric/sysora/main/crates/schema/schema/sysora-config.schema.json
```

## Keeping it current

A test compares the committed file with what the types generate now, and fails with the command that regenerates it:

```console
$ cargo test -p sysora-schema --features generate -- --ignored regenerate
```

The default configuration, as `sysora config show` prints it, is also validated against the schema in a test, so a key that the schema does not know fails the build.

## What the schema does not say

The schema describes the shape: the keys, their types, the enumerations and the defaults. It does not carry the checks that `sysora config check` makes by hand, such as a duration between 1 s and 1 h, that rule ids are unique, or that a threshold is below another. An editor that uses the schema accepts some files that `config check` refuses, and never the other way around: the schema forbids unknown keys, as the loader does.
