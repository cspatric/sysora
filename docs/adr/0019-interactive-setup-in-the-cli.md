# 0019. Guided setup is a command of the binary, not an install script

- **Status:** Proposed
- **Date:** 2026-12-14
- **Deciders:** Project owner

## Context

A person who installs Sysora from npm gets the `sysora` command and nothing else: no configuration file and no guided setup. The documents planned a `sysora init` ([Distribution](../distribution.md#first-run), [roadmap I0](../roadmap.md#i0-providers-credentials-and-sysora-init)), and until now the only way to a configuration was to copy an example and edit it. A bare `sysora` printed the usage and exited 2.

An npm package can run a `postinstall` script, and the setup could start there. The project decided against install scripts: no package of the pre-release runs one and none downloads anything ([Distribution](../distribution.md#binaries-and-npm), [ADR 0006](0006-ship-small-models-with-the-install.md)). Checked with npm 10.9.7 and a probe package: a `postinstall` script ran on a default install and did not run with `--ignore-scripts`.

Three more facts bear on the design. The configuration is strict, so a setup must not write what the agent would refuse ([ADR 0009](0009-toml-configuration.md)). Nothing in the agent reads a provider, a credential or an authority setting, and `sysora.toml` refuses those keys ([Configuration](../configuration.md#what-the-file-does-not-control), [ADR 0018](0018-operator-authority-in-a-policy-file.md)). And the commands searched only `/etc/sysora/sysora.toml`, so a person without root had no place for a configuration that they find without a flag.

[CONTRIBUTING.md](../../CONTRIBUTING.md) asks for an ADR before a change that writes outside the status file, the sinks and the logs. The new command writes one file, the configuration, and a backup of the file that it replaces. [ADR 0008](0008-cloud-native-agent-contract.md), point 5, is about the agent, which `sysora run` starts, and `sysora init` is run by a person and never by the agent.

## Decision

We will provide the guided setup as a command of the Rust binary, `sysora init`, and offer it on the first run, and not as an install script of the npm package.

1. **A command of the binary, not a script of the package.** `npm install` must not run code or download anything, and a `postinstall` script does not run with `--ignore-scripts`, which some CI setups and some people set. A command works the same after an install from npm, from a release tarball or from source, and it can be run again at any time.
2. **A bare first run offers a menu.** When `sysora` is run with no argument, with standard input and output on a terminal, with `SYSORA_CONFIG` unset and with no configuration file in the places of point 7, it opens a menu: set up, check this host (`sysora doctor`), show the commands, exit. npm runs no script, so this is where a person lands who types only `sysora` after installing the package. Every other bare invocation prints the usage and exits 2, as before, so a pipe, a script, a host that has a file and every invocation with an argument are unchanged.
3. **An in-house prompt crate.** The prompts live in a new crate, `sysora-prompt`, and not in a third-party prompt library. These are reasons of design and not measured facts. The crate adds no package to `Cargo.lock` besides itself, because it uses `rustix` and `thiserror`, which the workspace already uses, and only `sysora-cli` depends on it. A `Terminal` trait lets every prompt run against a scripted terminal and a virtual screen, so each path is tested without a terminal. The project controls how the terminal is put back, with Esc and Ctrl-C arriving as keys, and what a cancellation returns. The library installs no signal handler, because that is state of the whole process. The binary registers flags for SIGINT, SIGTERM and SIGHUP and gives one to the terminal, so a signal ends the prompt as a cancellation.
4. **Only settings that exist are offered.** The questions cover what the agent reads today: the interval, the collectors, the containers to follow and, after a warning that the Docker socket is root-equivalent, their names, where the records go, the status file, the recorder, the log level and format, and the memory of the models. It offers no provider, credential, model endpoint, `sudo`, remediation or authority setting. A question is added when the setting that it fills exists.
5. **The file is the minimal difference against the defaults, checked by a round trip.** `sysora init` writes the settings that differ from the built-in defaults, under a three line header, so the file stays short and a later change of a default still reaches the host. Before the disk is touched, the text is read back with the loader of the agent and compared with the configuration that was meant, and a difference is an error. The file is written to a temporary file in its directory, synced and renamed. An existing file is replaced only with consent, which is `--force` or a yes in the interactive setup, and a backup named `<file>.bak-YYYYMMDD-HHMMSS` is kept. `init` does not load the current configuration, so it works when that file is broken.
6. **Automation gets the same file without a terminal.** `--non-interactive` builds it from the defaults and the options, `--dry-run` prints it, and `--output` chooses where it goes. Without a terminal and without `--non-interactive`, the command refuses and says why. It never guesses an answer.
7. **A user-level configuration path.** The search order is `--config` or `SYSORA_CONFIG`, then `$XDG_CONFIG_HOME/sysora/sysora.toml` or `~/.config/sysora/sysora.toml`, then `/etc/sysora/sysora.toml`, then the built-in defaults. Root never reads the user file, because a process that runs as root should not obey a file that a home directory can change. A file that exists and is invalid is an error and never falls through to the next candidate. This amends the file selection of [ADR 0009](0009-toml-configuration.md).
8. **Cancelling is neither success nor failure.** Esc, Ctrl-C, SIGINT, SIGTERM and SIGHUP end the setup, write nothing, restore the terminal and exit with 130, the status that a shell reports for a process ended by SIGINT. A script can tell a cancelled setup from a failed one, which exits 1.

## Alternatives considered

- **A `postinstall` script in the npm package.** Not chosen. It runs code at install time, it is skipped with `--ignore-scripts`, it reaches only installs from npm, and it breaks the rule that no package runs an install script.
- **A third-party prompt library.** Not chosen, for the reasons of design in point 3. This is a judgment and not a result: no library was compared on binary size, compile time or behavior, and one may serve as well. The Consequences list what the in-house crate costs.
- **Documentation only: copy an example and edit it.** Still possible, and not enough. The first run has nothing to start from, and a mistake shows only when `sysora config check` or the agent refuses the file.
- **Write the whole configuration, as `sysora config show` prints it.** Not chosen. A full file freezes the defaults of one version on the host, and a later default would not reach it.
- **Ask for providers, credentials and permissions now.** Not chosen. Nothing reads the answers, and a question that does nothing misleads. They wait for milestone I0 of the [roadmap](../roadmap.md#i0-providers-credentials-and-sysora-init) and for ADR 0018.

## Consequences

- **Positive:**
  - A first run has a way forward, and a person without root has a place for a configuration that every command finds.
  - The file that is written is validated before it reaches the disk, and `sysora config check` accepts it.
  - Every prompt path runs in a test with no terminal, and a cancelled setup leaves the terminal as it found it and writes nothing.
- **Negative:**
  - The project maintains terminal code, which is raw mode, key decoding, drawing and character widths, instead of a dependency that others maintain. The width table is short and not the Unicode database, so a rare symbol can be misjudged by a column.
  - Linux only. The crate uses `termios` and `poll` through `rustix`.
  - A bare `sysora` on a terminal with no configuration file now waits for a key instead of printing the usage.
  - The `sysora` binary carries code that only `init` and the menu use. Its size and the footprint of the agent were not measured after the change, and the figures in the documents predate it. **Verify.**
  - For a regular user, the user file wins over the system file. After `sysora init` as that user, `sysora doctor`, `status` and `health` read the user file and not the file of a service that reads `/etc/sysora/sysora.toml`, unless `--config` says otherwise. The setup says so when both files exist.
- **Risks:** a lone Escape is taken as a cancellation after 40 ms without more bytes, so a key sequence that a slow connection splits could be read as Escape. This follows from the code and was not tested. **Verify.**
- **How it was verified:**
  - Scripted-terminal tests drive every prompt path of the setup and the menu: the defaults, a custom interval and its checks, the collectors, the container questions with and without a Docker socket, the destinations, the status file, the recorder, the advanced settings, starting over, cancelling, a dry run, replacing a file with a backup, a path that cannot be written, and the location of the file.
  - Tests start the real binary on a pseudo-terminal and type at it. They run a full walkthrough whose file `sysora config check` accepts, cancel with Esc, Ctrl-C and SIGTERM and see exit 130 and no file, check that the terminal is restored after Esc and after SIGTERM, check truecolor and UTF-8 output, and check that the menu opens only for a bare command on a terminal with no configuration and stays shut when a file exists, when `SYSORA_CONFIG` is set or when there is an argument.
  - Integration tests cover `init` without a terminal, from options, as a dry run, with `--force` and its backup, over a broken existing file, and a file in the user directory that the commands find without a flag.
  - **Not verified, Verify:** terminals other than the xterm-compatible one that the tests use, tmux and screen, any platform other than Linux, SIGINT and SIGHUP by a test (only SIGTERM is sent), and the menu through the npm launcher, which starts the binary with the terminal inherited according to its source.
- **Follow-ups:**
  - Providers, credentials, roles, budgets and authority are not offered. They wait for milestone I0, and authority also waits for ADR 0018, which is Proposed. All of that is Conceptual.
  - Later change: [ADR 0031](0031-providers-and-credential-references.md) adds an offer to set up a model provider after the setup, in builds with the `intelligence` feature. Roles, budgets and authority are still not asked for.
  - The project owner decides whether this ADR is accepted. Until then the command and the menu can be removed without touching the agent.
