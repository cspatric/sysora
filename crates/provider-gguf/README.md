# sysora-provider-gguf

Runs a local GGUF model for the neutral `Provider` trait by supervising a `llama-server` child
process (from the llama.cpp project) and talking to it through the OpenAI-compatible adapter.
No inference engine is linked into Sysora: the process boundary keeps a crash, a leak or a hostile
model file away from the agent, and the supervisor bounds what the child may do.

## What the supervisor guarantees

- **Fixed command line.** The arguments are `--model`, `--host 127.0.0.1`, `--port`,
  `--api-key-file`, `--alias` and, when configured, `--ctx-size` and `--threads`. No argument
  comes from a model reply or from a request, and nothing is run through a shell.
- **Empty environment.** The child starts with `env_clear()`: no variable of the agent reaches it.
- **Loopback only, authenticated.** The port is chosen by binding port 0 and releasing it. The
  child gets a random 256-bit key through a `0600` file inside a `0700` directory that is removed
  when the child stops. A child that fails to bind is seen as an early exit before any
  authenticated request is sent.
- **Pinned model.** The configuration carries the SHA-256 of the model file. Before the first start
  the file must be a regular file (not a symbolic link), start with the `GGUF` magic and version 2
  or 3, and match the digest; the check is repeated if the size or modification time changes.
- **Checked binary.** The `llama-server` path must be absolute, an executable regular file owned by
  this user or by root and not writable by group or others.
- **Resource limits.** Core dumps are disabled, the number of open files is lowered (256 by
  default) and an address space limit can be set. Limits are applied with `prlimit` right after the
  process starts and never raise an existing limit.
- **Own process group.** Stopping sends `SIGTERM` to the group, waits for the configured grace
  period and then sends `SIGKILL`. Dropping the provider stops the child.
- **Bounded diagnostics.** The last 4 KiB of the child's standard error are kept, cleaned, cut to
  400 characters and scrubbed of the key before they appear in an error.
- **Lazy start, bounded restarts.** The child starts on the first call and the call waits up to
  the startup timeout (independent of the call timeout, because loading a model can take longer
  than a request). A child that dies is restarted by the next call. After `max_failures` failures
  in a row the provider answers `Unavailable` without starting anything for the cooldown period.

## Limits of this design

- A `SIGKILL` of the agent itself leaves the child running until it is stopped by hand: the child
  has its own process group and Sysora does not install a parent-death signal.
- The model file could be replaced between the digest check and the moment the child opens it by
  someone who can write to it. Keep the model directory writable only by its owner.
- The environment is empty, so a `llama-server` build that needs `LD_LIBRARY_PATH` or a GPU
  runtime variable does not work. Use a build with a relative run path.
- The flags are those of the llama.cpp server documentation. They were not run against a real
  `llama-server` here: the tests use the `fake_llama_server` example, which speaks the same
  protocol. Running a real model is **Verify**.

## Example

```
use sysora_provider_gguf::GgufConfig;

let digest = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
let config = GgufConfig::new("/opt/llama/llama-server", "/models/m.gguf", digest, "local");
assert!(config.validate().is_ok());
```
