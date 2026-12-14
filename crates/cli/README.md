# sysora-cli

The `sysora` command line. It is a thin shell over [`sysora-agent`](../agent): most commands load a configuration, call the library and print the result, so everything they do can also be done from Rust. The guided setup, `init`, draws its questions with [`sysora-prompt`](../prompt).

```rust
use sysora_cli::{Cli, Command, ConfigCommand};
use clap::Parser;

let cli = Cli::try_parse_from(["sysora", "--config", "/etc/sysora/sysora.toml", "config", "check"])?;
assert!(matches!(cli.command, Command::Config { command: ConfigCommand::Check }));
# Ok::<(), clap::Error>(())
```

| Command | What it does |
| --- | --- |
| `init` | Create a configuration file with a guided setup, or with `--non-interactive` from the defaults and the options. It asks only for settings that the agent reads today, and it does not load the current configuration. |
| `run` | Run the agent until SIGINT or SIGTERM. Records go to the configured sinks, logs go to stderr. |
| `snapshot` | Collect twice and print what the collectors see right now, as text or JSON lines. |
| `status` | Print the status file a running agent keeps up to date. |
| `health` | Exit 0 when the agent runs and its status is fresh. Built for container and Kubernetes probes, opens no port. |
| `doctor` | Check the configuration, the environment, every collector, the model pack and the status file. With no configuration file it says that the built-in defaults apply and points to `init`. |
| `config check`, `config show` | Validate the configuration, or print the effective configuration as TOML. |
| `models list`, `models verify` | Inspect the installed model pack and verify the digest of every model file. |
| `replay` | Run the analysis again over a trace that the recorder wrote, and print the findings and incident events it produces. |
| `trace` | Summarise a trace: its header and the number of rounds, series, values and interruptions. |
| `version` | Print the version and the platform. |

`--config <PATH>`, or the `SYSORA_CONFIG` environment variable, selects the configuration file. Without either, the first file that exists of these is used: the user file, `$XDG_CONFIG_HOME/sysora/sysora.toml` or `~/.config/sysora/sysora.toml` (root never reads it), then `/etc/sysora/sysora.toml`. With none of them, the built in defaults apply. A path that is given but cannot be read or parsed is an error, never silently replaced by defaults, and a file that the search finds and that is invalid is an error too: the search does not go on to the next file.

`sysora` with no argument prints the help and exits 2, except on a first run: with standard input and output on terminals, `SYSORA_CONFIG` unset and no configuration file in any place of the search, it opens a menu that offers the setup, a host check and the list of commands. Esc or Ctrl-C leaves it.

Exit codes are `0` for success, `1` for a failed check, an unhealthy agent or an error, `2` for a usage error and `130` when the setup of `init` or the menu was cancelled, by Esc, Ctrl-C, SIGINT, SIGTERM or SIGHUP, with nothing written.

The [command reference](../../docs/cli.md#init) describes `init`, its options and the file it writes.

## Output

- Command results go to stdout. Diagnostics and errors go to stderr, prefixed with `error:`.
- `snapshot`, `status`, `replay` and `trace` take `--format json` and print machine readable output. `snapshot` prints one object per sample and `replay` the records of a sink as JSON lines, with its summary on stderr. `status` and `trace` print one object.
- `run` writes records as JSON lines to the configured sinks and logs to stderr, in the format chosen by `[logging]`.
