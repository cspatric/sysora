# 0046. Code intelligence: our own Git reader, tree-sitter symbols and confined patches

- **Status:** Accepted
- **Date:** 2026-12-18
- **Deciders:** Project maintainers

## Context

The Coder role (milestone I6) needs to read repositories, search them, understand their structure and produce patches. The code must be safe to point at an untrusted repository: a hostile repository must not be able to read or write outside the directory it is given, exhaust memory or time, or run code. The host agent must not link any of it ([modules.md](../modules.md), rule R1).

Three questions needed an answer:

- Which Git implementation reads objects, history and blame without running `git`.
- How symbols and outlines are produced for several languages.
- How a patch is parsed, validated and applied so that no path can escape.

Evidence collected for the Git question:

- `gix` 0.90, measured on this project's toolchain: a trivial program that opens a repository and reads `HEAD` pulled in 106 crates, took 43 s of wall time and 65.7 s of CPU for a release build, peaked at 507 MB of memory in the compiler, and produced a stripped binary of 1,809,744 bytes. `gix` 0.91 needs Rust 1.95, above the project MSRV of 1.89.
- Running the `git` program would add a process to every read, depend on the host's Git version and configuration, and execute repository-controlled configuration such as `core.fsmonitor` and hooks.

## Decision

- **Git.** We read Git ourselves in `sysora-code`: loose objects, pack files with deltas (verified by hash), references and packed references, revision syntax (`HEAD~2`, `^N`, `^{tree}`), trees, `log` with path filtering and history simplification, `blame` with rename following, the index and `status`. Everything is read-only, bounded by `GitLimits`, and never runs a program or reads repository configuration that could run one. Anything it does not understand is an explicit error, not a guess.
- **Symbols.** We use tree-sitter 0.26 with the grammars for Rust, Python, JavaScript, TypeScript (and TSX), Go, Java and C, each behind a Cargo feature (`lang-*`, `all-languages`, all behind `syntax`). We write our own definition queries per language, so outlines are the same shape in every language. Parsing is bounded by source size and a parse timeout, and user queries by a size, a match count and a time limit.
- **Patches.** A patch is parsed by a strict unified-diff parser into typed changes, every path goes through `RelativePath` (no absolute path, `.` or `..`, no empty component, NUL, control or invisible character, backslash, or spelling of `.git`), and files are only opened through a `WorkspaceRoot`, a directory handle that opens each component with `O_NOFOLLOW` relative to a directory handle, so a symbolic link is never followed. A patch can be applied as a dry run, reversed, and has limits on size, files, hunks and lines. A patch cannot create or change links, copies, binary files or submodules, and materializing a tree creates a symbolic link only when its target stays inside the workspace.

## Alternatives considered

- **`gix`.** The measurements above are the cost: size, build time, and a minimum Rust version above ours. It also offers much more than we need (network, config, worktree mutation), which is surface we would have to audit or switch off.
- **`git2` (libgit2).** C code in the process, a large attack surface for hostile repositories, and a build that needs a C toolchain and system libraries.
- **Running `git`.** Process per call, repository-controlled configuration and hooks, and a dependency on the host's version.
- **Upstream tree-sitter `tags.scm` queries.** They differ per grammar and are not stable in shape. Our own queries cost a few dozen lines per language and give uniform symbols.
- **A language server.** Heavy, stateful and per-language. It can still be added later as a sandboxed MCP server.

## Consequences

- **Positive:** a small dependency set, no child processes, no repository-controlled code paths, and one set of limits and errors. Cross-checks against real `git` (`rev-parse`, `log`, `blame`, `status`, linked worktrees, `git apply --check`, parsing `git diff -M`) pass.
- **Negative:** we own a Git parser. A repository that uses SHA-256 object names, the reftable backend, a split or sparse index or a newer repository format is refused by name. `status` does not evaluate filters or ignore rules and does not list untracked files. Submodules are not traversed. Tree-sitter grammars are C code that runs in the process. That is a memory-safety risk the Rust code cannot remove, and it is why parsing has a size and time bound and why `sysora-code` is not linked into the host agent.
- **Follow-ups:** fuzz the object, pack and patch parsers with a real fuzzer (today they have randomized tests and an attack corpus, not coverage-guided fuzzing). Measured for this change: with all seven grammars the `sysora` binary grows from 4,507,944 to 13,215,880 bytes (see [sandbox.md](../sandbox.md#binary-size)). The cost of each grammar alone was not measured, and a smaller set needs the CLI to expose the `lang-*` features.
