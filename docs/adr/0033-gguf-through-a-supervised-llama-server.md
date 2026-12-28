# 0033. Local GGUF models through a supervised llama-server

- **Status:** Accepted
- **Date:** 2026-12-18
- **Deciders:** project owner

## Context

[ADR 0015](0015-model-providers-data-classes-and-egress.md) lists in-process GGUF inference as an optional adapter. A GGUF file is untrusted input to a parser written in C++, and a model that runs in the process of the agent can crash it, exhaust its memory and read its secrets.

## Decision

The `gguf` provider does not load a model in the process. `sysora-provider-gguf` starts `llama-server` as a child, talks to it with the OpenAI-compatible adapter over `127.0.0.1` and stops it again.

- **Fixed argument list.** The arguments are `--model --host 127.0.0.1 --port --api-key-file --alias` and, when configured, `--ctx-size` and `--threads`. No string is given to a shell and no part of a model reply reaches the argument list. The environment of the child is empty.
- **Checks before the start.** The model is a regular file, not a symbolic link, with the `GGUF` magic and version 2 or 3, and its SHA-256 matches the pinned `model_sha256` (computed and written by `sysora config provider add` when it is missing). The binary is executable, not writable by group or others, and owned by the current user or root.
- **A private key for the child.** A random key is written to a file readable by its owner in a directory that only its owner can enter, passed with `--api-key-file` and removed when the provider is dropped.
- **Limits.** The child runs in its own process group. After the start its core size is zero and its open files are capped (256 by default), with an optional address space cap, never above what the parent inherited.
- **Lifecycle.** The child starts on the first call. A health wait polls the server and the process, with its own timeout (120 s by default) that does not depend on the call timeout. A stop sends SIGTERM to the group, waits a grace period (5 s) and sends SIGKILL. The port is chosen by binding a free one and releasing it, so another process can take it before the child binds it: a child that exits before it is ready with a bind error is started again on a new port, up to three times in one launch. A child that dies is started again by the next call. Three failures in a row open a cooldown of 30 s, during which no process is started.
- **Output.** The last 4 KiB of the child's stderr is kept, the key is removed from it before it is cut and only the last 400 characters appear in an error.

## Alternatives considered

- **In-process inference with a Rust or C++ binding.** It puts the parser and the model memory in the process that holds the credentials, and it adds a native build. Not chosen.
- **A server the user starts.** That path stays available through the `openai` and `ollama` adapters. The supervised child is for installations that want one configuration entry.

## Consequences

- **Positive:** a crash or a leak in the inference engine stays in a child with no secrets and a small environment, and the agent keeps a pinned file.
- **Negative:** a `SIGKILL` of the parent leaves the child running, because the kernel does not tell it. The limits are the ones of the parent's hard limits and not a sandbox.
- **Follow-ups:** the exact flags of `llama-server` and the behavior of a real binary were **not verified**: tests use a fake server that follows the same protocol. **Verify** against a real `llama-server` and a real model, including its handling of `--api-key-file`. GPU use was not tried.
