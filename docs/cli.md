# Command line

The `sysora` binary comes from the `sysora-cli` crate. It is a thin shell over the `sysora-agent` library: most commands load the configuration, call the library, and print the result. This page is the command reference. The configuration keys are in [configuration.md](configuration.md).

The version is `0.1.0-alpha.4`, a pre-release. Install it with `npm install -g sysora@next` once the three packages carry it, or download a static binary from the [release](https://github.com/cspatric/sysora/releases/tag/v0.1.0-alpha.4), or build one from source with `cargo build --release -p sysora-cli`, or run it with `cargo run -p sysora-cli -- <command>`. [Deployment](deployment.md) covers the other ways to install it.

This page describes the repository. These came in `0.1.0-alpha.2`, and the `0.1.0-alpha.1` binaries do not have them: the commands `init`, `agent start`, `agent stop`, `stop`, `incidents`, `diagnose`, `models install` and `completions`, the first-run menu, the user configuration file, exit code 130, the `pid` field of the status file, and the `[info]` line that `doctor` prints when no configuration file exists.

The commands `predict` and `service`, exit code 3, and the rotation of the agent log while the agent runs came in `0.1.0-alpha.4`, and the binaries of the earlier releases do not have them.

## Conventions

```text
sysora [--config <PATH>] <COMMAND>
```

- `--config <PATH>` is global, so it can also follow the command. The `SYSORA_CONFIG` environment variable does the same. Without either, the first file that exists in this order is used: the user file, `$XDG_CONFIG_HOME/sysora/sysora.toml` or `~/.config/sysora/sysora.toml` (root never reads it), then `/etc/sysora/sysora.toml`. When none exists, the built-in defaults apply. An explicit path that cannot be read or parsed is an error. So is a file that the search finds and that is invalid: the search does not go on to the next file.
- The agent writes **records** (findings and incident changes) to stdout as JSON lines, and its own **logs** to stderr. The level and the format of the logs, `text` or `json`, come from `[logging]`. Only `run` produces logs.
- A command that fails prints `error: <message>` on stderr.
- A command whose output is cut by a closed pipe, such as `sysora snapshot | head` or `sysora incidents --format json | head`, exits 0.
- `sysora` with no command prints the help and exits 2. The exception is a first run on a terminal, where it opens [a menu](#the-welcome-menu) instead.

| Exit code | Meaning |
| --- | --- |
| `0` | Success. |
| `1` | Failure: a failed check, an unhealthy agent, an invalid configuration, an unreadable status file, a setup that could not write its file, an agent that could not be started or stopped, an incident that does not exist, a model pack that could not be installed. |
| `2` | Usage error: an unknown flag, a bad value, or no command. |
| `3` | `predict`: at least one forecast series reaches its limit within the horizon, by its median. `reason`: the investigation escalated instead of giving a verified answer. A script can stop on it. |
| `4` | `fix` only: a patch exists and it is not verified. |
| `5` | `fix` only: the model found no patch, or the tests of the repository cannot be run, so nothing was attempted. |
| `130` | Interrupted: the setup of `init`, or the welcome menu, was cancelled with Esc or Ctrl-C or ended by SIGINT, SIGTERM or SIGHUP. Nothing was written. [`diagnose`](#diagnose) also exits with 130 when SIGINT or SIGTERM stops it early, after it has printed the report of the rounds that ran. |

## Commands

| Command | What it does |
| --- | --- |
| [`init`](#init) | Create a configuration file with a guided setup. |
| [`agent start`](#agent-start) | Start the agent in the background and wait until it reports. |
| [`agent stop`](#agent-stop-and-stop) | Ask the agent to stop and wait until it has. |
| [`stop`](#agent-stop-and-stop) | The same as `agent stop`. |
| [`service install`](#service-install) | Install the agent as a systemd service of the current user, and start it. |
| [`service uninstall`](#service-uninstall) | Stop that service and remove its unit. |
| [`service status`](#service-status) | Show whether that service is installed and running. |
| [`reload`](#reload) | Ask the running agent to read its configuration again and report the result. |
| [`incidents`](#incidents) | List the incidents the agent opened, or show one in detail. |
| [`diagnose`](#diagnose) | Run a short check of this host and print what the observers find. |
| [`run`](#run) | Run the agent until SIGINT or SIGTERM. |
| [`snapshot`](#snapshot) | Collect twice and print what the collectors see. |
| [`status`](#status) | Print the status file of a running agent. |
| [`health`](#health) | Probe for containers and Kubernetes. |
| [`doctor`](#doctor) | Check the configuration, the host and the model pack. |
| [`config check`](#config-check-config-show-and-config-schema) | Validate the configuration. |
| [`config show`](#config-check-config-show-and-config-schema) | Print the effective configuration as TOML. |
| [`config schema`](#config-check-config-show-and-config-schema) | Print the JSON Schema of the configuration file. |
| [`config provider`](#model-providers) | Add, list, show, remove or test model providers. Builds with the `intelligence` feature only. |
| [`config agent`](#model-providers) | Bind an agent role to a provider, or show the roles. Builds with the `intelligence` feature only. |
| [`provider test`](#model-providers) | Check one provider, or all of them. Builds with the `intelligence` feature only. |
| [`models list`](#models-list-models-verify-and-models-install) | List the models of the installed pack. |
| [`models verify`](#models-list-models-verify-and-models-install) | Verify the SHA-256 digest of every model file. |
| [`models install`](#models-install) | Verify a pack and copy it to the model directory. |
| [`models pull`](#models-pull) | Fetch a pack from a pinned source, verify it and install it. |
| [`models keygen`](#models-keygen-and-models-sign) | Create the Ed25519 key that signs model packs. Builds with the `sign` feature only. |
| [`models sign`](#models-keygen-and-models-sign) | Sign the manifest of a pack with that key. Builds with the `sign` feature only. |
| [`redact`](#redact) | Mask secrets in text from standard input. |
| [`replay`](#replay-and-trace) | Run the analysis again over a recorded trace. |
| [`trace`](#replay-and-trace) | Summarise a recorded trace. |
| [`predict`](#predict) | Forecast when a series reaches its limit, from a recorded trace. |
| [`hub`](#hub) | Run the Hub, operate it, or enroll this host with one. |
| [`code`](#code) | Read a repository: search, symbols, outline, blame, log, discovery. Needs the `code` feature. |
| [`sandbox`](#sandbox) | Check the isolation backends, or run a command in one. Needs the `sandbox` feature. |
| [`mcp`](#mcp) | Use MCP servers with pinned descriptions, or serve a read-only MCP server. Needs the `mcp` feature. |
| [`fix`](#fix) | Propose a patch for a defect in a repository and verify it with the tests of the repository, in a private copy. Needs the `coder` feature. |
| [`audit`](#audit-policy-action-and-session) | Create, verify and read the keyed audit chain. Built only with the `harness` feature. |
| [`policy`](#audit-policy-action-and-session) | Check, simulate and show the operator policy file. Built only with the `harness` feature. |
| [`action`](#audit-policy-action-and-session) | List, dry-run, apply and roll back remediation actions. Built only with the `harness` feature. |
| [`session`](#audit-policy-action-and-session) | List, show, resume and cancel agent sessions. Built only with the `harness` feature. |
| [`reason`](#reason) | Diagnose a case file with a language model and check every claim, or escalate. Needs the `reasoner` feature. |
| [`completions`](#completions) | Print the completion script of a shell. |
| [`version`](#version) | Print the version and the build target. |

## `init`

```console
$ sysora init [--output <PATH>] [--dry-run] [--force] [--no-animation]
$ sysora init --non-interactive [--output <PATH>] [--dry-run] [--force] [<answer options>]
```

Creates a configuration file with a guided setup. On a terminal it shows a banner, looks at the host while a spinner turns, asks a few questions with lists to choose from, shows the file it is about to write, and writes it only after a confirmation. With `--non-interactive` it asks nothing and builds the file from the defaults and the answer options, so a script can run it.

It asks only for settings that the agent reads today: the interval, the collectors, the container groups, the sinks, the status file, the recorder, the logs and the memory for models. Providers, credentials, a language model, remediation and operator authority are not offered, because nothing reads them yet. They are Conceptual and wait for [milestone I0](roadmap.md#i0-providers-credentials-and-sysora-init) and [ADR 0018](adr/0018-operator-authority-in-a-policy-file.md). [ADR 0019](adr/0019-interactive-setup-in-the-cli.md) records why the setup is a command of the binary and not an install script.

`init` does not load the current configuration, so it works when the file that exists is broken. To look at the host it runs every collector once, detects the environment, looks for the model pack and checks that the Docker socket exists, all with the built-in paths. Like the other commands, it uses the model pack next to its own executable when the built-in model directory does not exist ([ADR 0021](adr/0021-model-pack-next-to-the-binary.md)). It makes no network call and never opens the socket.

### Options

| Option | Meaning |
| --- | --- |
| `--output <PATH>` | Where to write the file. Without it, the global `--config` or `SYSORA_CONFIG` decides, and then the [default place](#where-it-writes). |
| `--non-interactive` | Ask nothing: use the defaults and the answer options. |
| `--dry-run` | Write nothing. With `--non-interactive` it prints the file. In the interactive setup it asks everything, shows the file, and ends without saving. |
| `--force` | Replace an existing file, keeping a backup of it. In the interactive setup it skips the question about replacing the file. |
| `--no-animation` | Turn the animations off. They are also off when `CI` or `SYSORA_NO_ANIMATION` is set or `TERM` is `dumb`. See [what the terminal can show](../crates/prompt/README.md#what-the-terminal-can-show). |

The answer options need `--non-interactive`. Without it they are a usage error, because the interactive setup asks every question itself and would otherwise ignore them:

| Option | Default | Meaning |
| --- | --- | --- |
| `--interval <DURATION>` | `10s` | Time between two collection rounds. |
| `--collectors <LIST>` | all | Collectors to enable, separated by commas. An unknown name is a usage error that lists the valid ones. |
| `--sink <SINK>` | `stdout` | Where the records go: `stdout`, `file` or `both`. |
| `--sink-path <PATH>` | the records file | File for `--sink file` and `--sink both`. It is an error with `stdout`. |
| `--status-path <PATH>` | the status file | Where the agent writes its status. |
| `--no-status` | off | Do not write a status file. It conflicts with `--status-path`. |
| `--record` | off | Record every round to a trace file. |
| `--record-path <PATH>` | the trace file | Trace file for `--record`. It requires `--record`. |
| `--log-level <LEVEL>` | `info` | `error`, `warn`, `info`, `debug` or `trace`. |
| `--log-format <FORMAT>` | `text` | `text` or `json`. |

The records file, the status file and the trace file depend on who runs the command, see [Where it writes](#where-it-writes). A path given to an option must be absolute, and a relative one is an error that names the option. The container groups, the container names and the memory for models are only asked in the interactive setup, and keep their defaults with `--non-interactive`.

### What it asks

The questions come in this order, and a question that does not apply is skipped.

1. **This host.** A note with what the look found: the environment, how many collectors can run here and which cannot, the state of the model pack, and whether the setup is for root or for your user. It asks nothing.
2. **Interval.** Every 2 seconds, every 10 seconds (recommended, and the default), every 30 seconds, every minute, or another value of at least 1 second, typed as `45s`, `5m` or `1h`.
3. **Collectors.** A list of every collector. The ones that can run here are checked, and one that cannot is unchecked with the reason. At least one must stay checked.
4. **Containers.** Only when the `cgroup` collector is checked and the look found container groups: Docker with systemd cgroups, Docker with cgroupfs, or Podman. Each group left checked becomes a pattern in `collectors.cgroup.paths`. When more containers match than `max_cgroups` allows, it says so. When a Docker group is chosen and the Docker socket exists, it warns that access to the socket is root-equivalent and asks whether to show container names instead of ids, with no as the default.
5. **Records.** The screen, a file, or both, and the path of the file.
6. **Status file.** The recommended place for this user, another place, or no status file, which stops `sysora status`, `sysora health`, `sysora agent start` and `sysora stop` from working.
7. **Recorder.** Whether to record every round to a [trace](recording.md), with an estimate of the disk it takes per day at the chosen interval, from about 2.2 kilobytes a round as measured on one real host, and the path of the trace. No is the default.
8. **Advanced settings.** Whether to change the log level, the log format and the memory for models in megabytes. No is the default.
9. **Where to save.** Only when `--output`, `--config` and `SYSORA_CONFIG` do not say, and never with `--dry-run`: the default place for this user, or a path typed in. A typed path may start with `~/`, must otherwise be absolute, and cannot be a directory. When the file exists, it asks `Replace it? A backup of the old file is kept.`, and asks for another path when the answer is no. `--force` skips the question.
10. **Review.** The file it would write is shown. The choices are to save it, to start over, or to cancel. With `--dry-run` the first choice is to finish without saving.

After it saves, it prints the path, the backup when there is one, and the next steps: [`sysora doctor`](#doctor), [`sysora diagnose`](#diagnose), [`sysora agent start`](#agent-start), `sysora status` and `sysora stop`. It warns when the file is somewhere that the commands do not search, because `--config` or `SYSORA_CONFIG` is then needed to use it. It also says when a system-wide file exists and the user file takes precedence over it.

Up and Down move, Enter chooses, Space toggles a choice in a list with several, and Esc cancels. [The prompt crate](../crates/prompt/README.md#keys) lists every key.

### What it writes

The file lists only the settings that differ from the built-in defaults. A header of three comment lines comes first: it says that `sysora init` wrote the file, that only the settings that differ from the defaults are listed, and that `sysora config show` prints all of them. The sections follow in a fixed order, and the keys of a section are sorted by name. As root, `--non-interactive` without answer options writes the header alone, which is a valid configuration.

This is the file for a regular user who runs `sysora init --non-interactive --interval 5m --collectors memory,load,cpu --log-level debug --log-format json`, without its header:

```toml
[agent]
interval = "5m"

[store]
stale_after = "30m"

[collectors]
enabled = [
    "memory",
    "load",
    "cpu",
]

[status]
path = "/run/user/1000/sysora/status.json"

[logging]
format = "json"
level = "debug"
```

`store.stale_after` is in the file because the interval needs it: it must be at least three intervals, and the setup raises it to six intervals when that is more than its default of 10 minutes. `status.path` is in the file because the default, `/run/sysora/status.json`, is a system path that a regular user cannot normally create, so a file written for a regular user sets it, unless the status file is turned off.

Before it touches the disk, `init` parses the text it produced with the reader that the agent uses and compares the result with the configuration that was chosen. If they differ, it stops with `the configuration did not read back as intended, so nothing was written`. It also stops when the agent would refuse the configuration. The write is atomic: the text goes to a temporary file in the same directory, which is synced and renamed over the target, and missing directories are created. An existing file is replaced only with `--force`, or after the question in the interactive setup, and a copy of it is kept first as `<file>.bak-YYYYMMDD-HHMMSS`, in UTC.

### Where it writes

The file goes to `--output`. Without it, it goes to the path of the global `--config` or `SYSORA_CONFIG`. Without those, it goes to the default for whoever runs the command. An environment variable counts only when it holds an absolute path.

| | Regular user | Root |
| --- | --- | --- |
| Configuration | `$XDG_CONFIG_HOME/sysora/sysora.toml`, or `~/.config/sysora/sysora.toml` | `/etc/sysora/sysora.toml` |
| Status file | `$XDG_RUNTIME_DIR/sysora/status.json`, or `status.json` in the state directory | `/run/sysora/status.json` |
| Records file and trace | `records.jsonl` and `trace.jsonl` in the state directory, which is `$XDG_STATE_HOME/sysora` or `~/.local/state/sysora` | `records.jsonl` and `trace.jsonl` in `/var/lib/sysora` |

A file saved outside the places of the [search](#conventions) is not found by the other commands unless `--config` or `SYSORA_CONFIG` points to it, and the setup says so.

### Cancelling

Esc and Ctrl-C at any question cancel the setup, and so do SIGINT, SIGTERM and SIGHUP. Nothing is written, the terminal is restored, the setup prints `Cancelled. Nothing was written.`, and the exit code is 130. A standard input that ends before the questions are answered is a failure with exit 1, not a cancellation.

The signals are handled only while the questions are on the screen. When the setup or the menu is over, they have their default effect again, so Ctrl-C ends the host check that the menu starts.

### Non-interactive

Without a terminal, and without `--non-interactive`, `init` refuses to guess:

```console
$ sysora init < /dev/null
error: sysora init asks questions and needs a terminal, pass --non-interactive to use the defaults and the options instead
```

With `--non-interactive` it builds the file from the defaults and the answer options, parses the text back and compares it before it writes, as the interactive setup does, and prints `Wrote <path>`. The first command below writes the file that follows them. The second command reads it back, the third shows that an existing file is not replaced without `--force`, and the fourth replaces it and keeps a backup:

```console
$ sysora init --non-interactive --output /home/me/sysora.toml --interval 30s --sink file --sink-path /home/me/records.jsonl --no-status
Wrote /home/me/sysora.toml
$ sysora config check --config /home/me/sysora.toml
configuration is valid (/home/me/sysora.toml)
$ sysora init --non-interactive --output /home/me/sysora.toml
error: /home/me/sysora.toml already exists, pass --force to replace it (a backup is kept)
$ sysora init --non-interactive --output /home/me/sysora.toml --force
Wrote /home/me/sysora.toml
Kept the previous file as /home/me/sysora.toml.bak-20261214-165000
```

```toml
[agent]
interval = "30s"

[[sinks]]
keep = 3
kind = "file"
max_bytes = 67108864
path = "/home/me/records.jsonl"

[status]
enabled = false
```

`--dry-run` prints the file on stdout and writes nothing. A bad value of an answer option is refused before anything is written. An unknown collector, a log level or format that is not listed, `--no-status` with `--status-path`, and `--record-path` without `--record` are usage errors with exit 2. `--sink-path` without a file sink, a relative path, and an interval under 1 second exit 1 with a message that names the cause.

`init` exits 0 when it wrote the file or finished a dry run, and 1 when it could not: an existing file without `--force`, no terminal, a refused value, a path it cannot write, or an input that ended early. It exits 2 for a usage error and 130 when it was cancelled.

### The welcome menu

`sysora` with no argument opens a menu instead of printing the help when all of these hold: standard input and standard output are both terminals, `SYSORA_CONFIG` is not set, and no configuration file exists in any place of the [search](#conventions). That is a first run. It is what `sysora` does the first time after `npm install -g sysora@next`, because npm runs no script when it installs the package. The menu offers:

| Choice | What it does |
| --- | --- |
| Set up Sysora | The setup described above, which also asks where to save the file. |
| Check this host | Runs [`sysora doctor`](#doctor) and exits with its code. |
| Show the commands | Prints the help that `sysora --help` prints and exits 0. |
| Exit | Prints `Run sysora again whenever you want to set it up` and exits 0. |

Esc and Ctrl-C leave the menu with exit 130. The menu opens only for `sysora` alone, so any argument skips it. In a script or a pipe, with `SYSORA_CONFIG` set, or once a configuration file exists, `sysora` with no command prints the help and exits 2.

**Verify.** The interactive setup and the menu are tested with scripted terminals, and with a real pseudo-terminal on which the binary runs with `TERM` set to `xterm-256color` or to `dumb`. Those tests send SIGTERM, SIGINT and SIGHUP to the setup and SIGINT to the menu. The setup and the menu are not verified on other terminals, in tmux or screen, or on any system other than Linux.

## `agent start`

```console
$ sysora agent start
```

Starts the agent in the background and returns when the agent has reported its status. It runs this binary again as [`sysora run`](#run), with the same configuration file. Use it to try the agent as the current user, or for a short run: nothing starts the agent again after a crash, a logout or a reboot. To keep it running without root access, [`sysora service install`](#service) makes a systemd service of your user. [Deployment](deployment.md#without-root-access) shows how to do the same by hand, and [the unit](deployment.md#bare-metal-or-vm-with-systemd) for systemd.

The command has no options of its own. `--config` and `SYSORA_CONFIG` choose the configuration, as for every command. It works in this order, and a step that fails ends it with exit 1:

1. **The status file is on.** `[status] enabled` must be `true`, which is the default. Sysora finds the agent again through the status file, so an agent started without one would run where `sysora stop`, `sysora status` and `sysora health` cannot see it. Nothing is created in that case.
2. **No agent runs yet.** It reads the status file at `status.path` and looks for the process that wrote it, as [`stop`](#how-the-agent-is-found) does. It does not start a second agent next to a running one, and it does not start when it cannot tell whether one runs.
3. **The status file can be written.** It creates the directory of `status.path` when that is missing, as the agent does, creates a probe file named `.sysora-probe-<pid>` in it, with the pid of the command, and removes the file again. If any of that fails, it ends here: it prints nothing on stdout, creates no log and starts no agent. The agent writes its status file in that directory on every round, so an agent that could not would run where nothing can find it.
4. **The log.** It opens the log file, see [The log](#the-log).
5. **The process.** It starts `sysora run`, with `--config <file>` when the configuration came from a file. The new process reads nothing from the terminal, because its standard input is `/dev/null`, and it writes its output to the log. It is in its own process group, so a Ctrl-C at the terminal is not sent to it.
6. **The wait.** It waits up to 10 seconds for the status file to say `running` and to name the new process in `pid`, checking every 100 milliseconds.

It exits 0 when it started the agent, and 1 when it did not. The cases of exit 1 include an invalid configuration, a status file that cannot be read, a status directory that cannot be written, and a log that cannot be opened.

### What it prints

When the agent reports, the command prints the process id and three lines:

```console
$ sysora agent start --config /home/me/sysora.toml
Started the agent (pid 1520644).
  config  /home/me/sysora.toml
  log     /home/me/.local/state/sysora/agent.log
  next    sysora status, then sysora stop when you are done
```

`config` is the file that was loaded, as it was given, or `built-in defaults` when no file was found. `log` is the file that this start writes to. A second start next to a running agent is refused:

```console
$ sysora agent start --config /home/me/sysora.toml
error: an agent is already running (pid 1520644), stop it first with `sysora stop`
```

A status file that the user cannot write is refused too, before the log is opened. The message names the path, the error of the operating system and the way out:

```console
$ sysora agent start --config /home/me/sysora.toml
error: cannot write the status file /home/me/ro/status.json: Permission denied (os error 13). `sysora agent start` finds the agent again through that file, so it has to be somewhere you can write: `sysora init` sets that up for your user, or change `path` in [status]
```

When the agent exits before it reports, the command shows the end of the log: at most the last 8 lines that this start wrote. A file sink in a directory that the user cannot write is one cause:

```console
$ sysora agent start --config /home/me/sysora.toml
error: the agent exited right after it started (exit status: 1)
the end of /home/me/.local/state/sysora/agent.log:
  2026-12-14T21:35:29.854896Z  INFO no model pack found, running with the statistical observers only dir=/usr/share/sysora/models
  error: cannot write to /home/me/ro/records.jsonl: Permission denied (os error 13)
```

When the agent runs but has not reported after 10 seconds, the command still exits 0. Its first line says so, and the three lines that follow are the same as above:

```text
Started the agent (pid 1538249), but it has not reported its status after 10s.
```

The directory of the status file can be written at that point, because step 3 checked it, and the agent writes its first status before its first round. So this is a slow start and not a wrong setting. The agent keeps running. Run [`sysora status`](#status) a little later: once the agent has reported, `stop` finds it too. Until then nothing can find it through the status file, so `sysora stop` says that there is no agent to stop, and another `agent start` starts a second agent. If it never reports, stop it with `kill <pid>`, using the pid that was printed, and read the log.

The built-in default of `status.path`, `/run/sysora/status.json`, is in a directory that a regular user cannot create, because `/run` belongs to root. A regular user with no configuration file gets the refusal above. Run [`sysora init`](#init) before the first start, which writes a path that the user can use, or set `path` in `[status]`.

**Verify.** With no configuration file, `agent start` was run once by hand as a regular user, in an empty home directory, on a build that has the status directory check. It exited 1 with the refusal above, wrote nothing on stdout and created nothing in the home directory. Tests cover the refusal with a status directory that cannot be created, for the check and for the binary. No test and no run of this build reached the 10-second case, which needs an agent that takes longer than that to report. The sample line comes from an earlier build, in the case that is now refused.

### The log

The agent's output goes to `agent.log` in the state directory. For a regular user the state directory is `$XDG_STATE_HOME/sysora` or `~/.local/state/sysora`, and for root, and when there is no home directory, it is `/var/lib/sysora`. The directory is created when it is missing. The file is created with mode 0600 and is appended to, so the lines of earlier runs stay.

It holds what `run` writes to stderr, which is the logs, in the level and the format of `[logging]`. It also holds what `run` writes to stdout, which is the records of a `stdout` sink. That sink is the default, so without `[[sinks]]` every finding and incident record is a JSON line in this file. Add a file sink to keep the records apart, and to let [`incidents`](#incidents) read the incidents that are resolved.

The log is kept to 16 MiB with three numbered copies, `agent.log.1` to `agent.log.3`, the newest first. Two things rotate it:

- **A start** that finds the log larger than 16 MiB moves `agent.log.2` to `agent.log.3` and `agent.log.1` to `agent.log.2`, which drops an older `agent.log.3`, and then moves the log to `agent.log.1`.
- **The running agent.** `agent start` gives the agent the variable `SYSORA_AGENT_LOG` with the path of the log, and `run` then starts a thread named `sysora-log-rotation`. Once a minute the thread looks at the size of that file. When it is over 16 MiB, it shifts the copies as above, copies the log to `agent.log.1` and truncates the log in place. The agent keeps its handle, which was opened for appending, so it goes on writing at the start of the same file. A line written between the copy and the truncation is in neither file. The log can grow past 16 MiB for up to a minute, and when a rotation fails the thread says nothing and tries again a minute later.

An agent that `agent start` did not start has neither the variable nor the thread, so Sysora does not rotate its output. That includes an agent that [`service install`](#service) made, whose output goes to the journal, and one that you start by hand with `sysora run`.

### What it does not do

- It writes no pid file and does not daemonize with a double fork. The agent is an ordinary process of the same binary, and the status file is what names it.
- It does not restart the agent after a failure, a logout or a reboot. A service manager does that, see [Deployment](deployment.md#bare-metal-or-vm-with-systemd), and [`sysora service install`](#service) sets one up for your user without root.
- It sets no priority and no limit. The commands in [Without root access](deployment.md#without-root-access) start the agent with `nice`, `ionice` and `ulimit`.
- It does not stop or replace an agent that runs. Run `sysora stop` first.

**Verify.** One check by hand, on one host, showed that closing the terminal does not stop the agent. An interactive shell on a pseudo-terminal ran `sysora agent start` and was closed. The agent kept running, `sysora status` still showed it, and `sysora stop` stopped it. No test covers this and it is not a guarantee. It was not checked on a host where systemd-logind has `KillUserProcesses=yes`, which may end the agent when the user logs out, nor when a service manager starts `sysora agent start`. The command was not run through the npm launcher either: the launcher starts the platform binary, and that binary starts `run` from its own path. The rotation of the running agent is covered by tests with small limits, and an agent that `agent start` launched was seen to carry the variable and the thread. No agent has run until its log reached 16 MiB.

## `agent stop` and `stop`

```console
$ sysora agent stop [--timeout <DURATION>]
$ sysora stop [--timeout <DURATION>]
```

Asks the agent to stop and waits until it has. `stop` is a shorter name for `agent stop`: the two are the same command and take the same option. It stops the agent that [`agent start`](#agent-start) started, and any other agent that writes the status file of the configuration, such as one that `run` started in another terminal, as long as the process belongs to your user or you are root.

| Option | Default | Meaning |
| --- | --- | --- |
| `--timeout <DURATION>` | `10s` | How long to wait for the process to exit after the signal, such as `500ms`, `5s` or `1m`. A value that is not a duration is a usage error. |

### How the agent is found

There is no pid file. The agent records its process id in the status file, in `pid`, and `stop` reads it there, from `status.path`. So it needs `[status] enabled = true` and the same configuration as the agent. These are the first fields of the file:

```console
$ sysora status --format json --config /home/me/sysora.toml | head -8
{
  "version": "0.1.0-alpha.4",
  "running": true,
  "pid": 1550857,
  "started_at": 1797285069164,
  "updated_at": 1797285069165,
  "interval": "2s",
  "ticks": 1,
```

`stop` reads `running`, `pid`, `started_at`, `updated_at` and `interval`. It trusts the pid only after it has looked at the process:

- `/proc/<pid>/stat` must exist, and the process must not be a zombie.
- `/proc/<pid>/comm` must say `sysora`.
- The process must have started within 60 seconds of `started_at` in the status file. The start time of the process comes from its `stat` and from the boot time in `/proc/stat`. A process that got the number of an agent that is gone fails this check.

What `stop` does depends on the status file and on these checks. A status file is fresh when it is no older than three intervals, the limit that [`health`](#health) uses.

| The status file | The process | What `stop` prints | Exit |
| --- | --- | --- | --- |
| does not exist | | `There is no status file at <path>, so there is no agent to stop here.` | `0` |
| says that the agent stopped | | `The agent is not running, it stopped <age> ago.` | `0` |
| says that it runs | is the agent | Sends SIGTERM, waits, then `Stopped the agent (pid <pid>).` | `0` |
| says that it runs | exited before the signal arrived | `The agent (pid <pid>) had already exited.` | `0` |
| says that it runs, and is not fresh | does not exist, or is not the agent | `The agent is not running: process <pid> is gone and the status file is stale.` | `0` |
| says that it runs, and is fresh | does not exist | `error: cannot tell whether the agent that updates <path> is running here: no process <pid> exists here, but the status was updated <age> ago, so the agent may run in another pid namespace such as a container` | `1` |
| says that it runs, and is fresh | is not the agent | `error: cannot tell whether the agent that updates <path> is running here: process <pid> cannot be the agent: <reason>` | `1` |
| says that it runs, and has no `pid` | | `error: cannot tell whether the agent that updates <path> is running here: the status file does not name the process, it was written by an older version` | `1` |
| cannot be read, or is not valid | | `error: cannot read <path>: <cause>`, or `error: <path> is not a valid status file: <cause>` | `1` |

The reason for a process that is not the agent is ``the process is `sleep`, not `sysora` ``, with the name of the other program, or `the process started at <time>, but the agent that wrote the status started at <time>`. When the status file is fresh and the process does not match, `stop` refuses to guess: the agent may be alive where this command cannot see it. It never signals a process that is not the agent. A process that passes the checks is stopped whatever the age of the file, so a hung agent that stopped updating it can be stopped too.

### What it sends

It sends SIGTERM to that one process, not to its group, and never SIGKILL. The agent stops as [`run`](#run) describes: it flushes the sinks, writes a final status with `running` set to false, and exits 0. The status file stays, so a later `stop` finds it and says that the agent is not running.

Then `stop` waits for the process to be gone, checking every 100 milliseconds. A process is gone when its entry in `/proc` has vanished or is a zombie, or when its number belongs to a process that started later. This is a stop that worked, and a second one right after it:

```console
$ sysora stop --config /home/me/sysora.toml
Stopped the agent (pid 1520644).
$ sysora stop --config /home/me/sysora.toml
The agent is not running, it stopped 11s ago.
```

When the process is still there after `--timeout`, the command exits 1 and leaves the agent running:

```console
$ sysora stop --timeout 2s --config /home/me/sysora.toml
error: the agent (pid 1521173) was asked to stop and still runs after 2s, it was not killed
```

### Edge cases

- **Repeating it is safe.** With no agent, `stop` says so and exits 0, so a script can run it without a check first.
- **Another user's process.** When the signal is refused because the process belongs to another user, `stop` exits 1 with `error: not allowed to stop process <pid>: it belongs to another user, run this command as that user or as root`. **Verify.** The refusal is derived from the error that `kill` returns. No test and no run by hand sent a signal to a process of another user.
- **The status file is off.** With `[status] enabled = false`, `stop` exits 1 with `error: the status file is turned off in the configuration, so a running agent cannot be found: stop it with its service manager or with kill`.
- **A service manager.** The unit of [Deployment](deployment.md#bare-metal-or-vm-with-systemd) runs the agent with `DynamicUser=yes`, so the process belongs to another user than yours, and a regular user cannot signal it. Stop that agent with `systemctl stop sysora`. **Verify.** `stop` was not run against a systemd service.
- **Another status path.** `stop` reads `status.path` from its own configuration. Pass the same `--config` as the agent, or it looks at another file.

### What it does not do

- It does not kill an agent that does not exit, and it does not send any signal other than SIGTERM.
- It does not look for processes called `sysora`, as `pkill` would. The agent that the status file names is the only one it can stop.
- It does not delete the status file or the log.

## `service`

```console
$ sysora service install
$ sysora service status
$ sysora service uninstall
```

Runs the agent as a systemd service of the current user, with no root access and no `sudo`. [`agent start`](#agent-start) is for a try or a short run, and nothing starts its agent again after a crash, a logout or a reboot. systemd restarts a user service after a failure, and with [lingering](#lingering) it also starts it at boot. The unit for the whole host, which needs root, is in [Deployment](deployment.md#bare-metal-or-vm-with-systemd).

`--config` and `SYSORA_CONFIG` choose the configuration, as for every command.

### `service install`

```console
$ sysora service install --config ~/sysora/sysora.toml
```

It works in this order, and a step that fails ends it with exit 1:

1. **Not root.** The service runs as the user who installs it, so the command refuses to run as root. [The unit for the whole host](deployment.md#bare-metal-or-vm-with-systemd) is for that.
2. **A configuration file.** It refuses to install with the built-in defaults, because a service has to read a file again every time it starts. Pass `--config <file>`, or run [`sysora init`](#init) first.
3. **A unit that is not ours.** The unit is `sysora.service` in `$XDG_CONFIG_HOME/systemd/user`, or in `~/.config/systemd/user`. A unit that an earlier `service install` wrote is replaced, so running the command again is safe. A unit that something else wrote stops the command, unless `--force` is given, and then the old file is kept as a backup next to it.
4. **`--dry-run` ends here.** It prints the unit and the commands that would run, and changes nothing. Steps 1 to 3 still apply to it.
5. **The status file can be written.** The same check as step 3 of [`agent start`](#agent-start). It is skipped when `[status] enabled` is `false`.
6. **No other agent.** Unless `--no-start` is given, and unless the status file is turned off, the command stops when the status file names an agent that runs and is not this service, with the message of `agent start`: `an agent is already running (pid N), stop it first with sysora stop`. Two agents would write the same status file and the same record files, so stop the one that `agent start` made, then install. An agent that the status file names but that cannot be identified, for example one in another pid namespace, also stops the command.
7. **Write, reload, enable, start.** It writes the unit to a temporary file and renames it, with mode 0644. Then it runs `systemctl --user daemon-reload`, `systemctl --user enable sysora.service` and `systemctl --user restart sysora.service`. It uses `restart` so that a second `install` makes the service read the new unit.
8. **Lingering.** It asks `loginctl` whether lingering is on and says so, see [Lingering](#lingering).

| Option | What it does |
| --- | --- |
| `--dry-run` | Print the unit and the steps, and change nothing. |
| `--no-start` | Write and enable the unit but do not start it. The output says how to start it. |
| `--force` | Replace a unit that this command did not write, and keep a backup of it. |
| `--enable-linger` | Also run `loginctl enable-linger` for your user, when lingering is off. |

On a development host it printed this, with the paths replaced:

```console
$ sysora service install --config ~/sysora/sysora.toml
Installed /home/me/.config/systemd/user/sysora.service.
  runs     /usr/local/bin/sysora run --config /home/me/sysora/sysora.toml
  limits   256M of memory and 64 tasks
  started  yes
  next     sysora service status
Lingering is off, so the service stops when you log out and does not start at boot. Run `loginctl enable-linger` once to change that, or run this command again with --enable-linger. Some hosts let only an administrator do it.
```

### The user unit

```ini
[Unit]
Description=Sysora observer agent (installed by sysora service install)
Documentation=https://github.com/cspatric/sysora

[Service]
Type=simple
ExecStart="/usr/local/bin/sysora" run --config "/home/me/sysora/sysora.toml"
ExecReload=/bin/kill -HUP $MAINPID
Restart=on-failure
RestartSec=5s
TimeoutStopSec=15s
NoNewPrivileges=yes
LockPersonality=yes
RestrictRealtime=yes
RestrictSUIDSGID=yes
MemoryMax=256M
TasksMax=64

[Install]
WantedBy=default.target
```

- **The paths.** `ExecStart` names the binary that ran the command and the configuration file by absolute path, quoted for the unit syntax. A path with a control character is refused. If you replace the binary, restart the service with `systemctl --user restart sysora`, and if you move it, run `service install` again.
- **The limits.** `MemoryMax` and `TasksMax` are the values of the unit in `deploy/systemd`. A cgroup limit applies only when the controller is available to the user manager, and `cat /sys/fs/cgroup/user.slice/user-$(id -u).slice/user@$(id -u).service/cgroup.controllers` lists the controllers it has. `memory` has to be in that list for `MemoryMax` to work. On the development host the list was `cpu memory pids`.
- **The hardening.** The unit keeps four of the options of the unit in `deploy/systemd`: `NoNewPrivileges`, `LockPersonality`, `RestrictRealtime` and `RestrictSUIDSGID`. It does not set `DynamicUser`, `ProtectSystem`, `ProtectHome`, `PrivateTmp`, `PrivateDevices`, the other `Protect*` options, `RestrictAddressFamilies`, `IPAddressDeny`, `RestrictNamespaces`, `MemoryDenyWriteExecute`, `SystemCallFilter` or the empty capability sets. A user manager can apply some of them only on some hosts, and none was tried here. The agent runs with everything that your user can do, and it only reads. Add what your host allows with `systemctl --user edit sysora`.
- **The output.** The agent's output goes to the journal, which is where systemd sends the output of a service by default, and not to `agent.log`. `journalctl --user -u sysora.service` showed it on the development host. The [log rotation](#the-log) of `agent start` does not run there.

### Lingering

A user manager runs only while the user has a session, unless lingering is on. Without it the service starts at the first login and stops at the last logout, and it does not start at boot. `service install` and `service status` read the state with `loginctl show-user <uid> --property=Linger --value` and print one of three lines: that lingering is on, that it is off with the commands to change it, or that they could not tell.

`--enable-linger` runs `loginctl enable-linger <uid>` when it is off. That changes a setting of the host that stays after the command ends, which is why Sysora does it only when you ask. On some hosts polkit lets only an administrator do it. Then an administrator runs `loginctl enable-linger <user>` once, and the service needs nothing else from them.

### `service status`

```console
$ sysora service status
unit     /home/me/.config/systemd/user/sysora.service (written by sysora service install)
state    active (running), enabled, pid 2176067
Lingering is off, so the service stops when you log out and does not start at boot. Run `loginctl enable-linger` once to change that, or run this command again with --enable-linger. Some hosts let only an administrator do it.
```

It prints the path of the unit and who wrote it, `written by sysora service install` or `not written by sysora`, then the state that systemd reports, then the lingering line. It exits 0 when the service is active and 1 in every other case. With no unit it prints `none at <path>` and says how to create one.

### `service uninstall`

It runs `systemctl --user disable --now sysora.service`, removes the unit and runs `systemctl --user daemon-reload`. It prints `No user service is installed at <path>.` and exits 0 when there is no unit, and it refuses to touch a unit that it did not write. `--dry-run` prints the steps and changes nothing. It leaves the configuration, the data of the agent and lingering as they are.

### What `service` does not do

- It does not install the unit for the whole host, and it never calls `sudo`.
- It does not change lingering unless you pass `--enable-linger`.
- It does not copy or install the binary. If you run it from a build directory, the unit names that path.
- It does not work on a host without systemd, or in a session that has no user manager, for example after `su` or `sudo -u`, or in most containers. `systemctl --user` fails there, and the command prints what it said with a hint and exits 1. Use `agent start`, or run `sysora run` under your own supervisor.

**Verify.** It was run end to end twice, on one Ubuntu 24.04 host with systemd 255 and a user manager, lingering off, with a debug build. `install --dry-run` printed the unit and wrote nothing. `install` wrote the unit and started the service, `status` showed `active (running), enabled`, and `systemctl --user show` reported `MemoryMax=268435456`, `TasksMax=64` and `NoNewPrivileges=yes`. `sysora status` read the status file of the service agent, and `install` again replaced the running service with a new process. `install` next to an agent that `agent start` had made stopped with the message of step 6 and wrote no unit, and with `--no-start` it went through. `agent start` next to the service refused too. `uninstall` stopped the service and removed the unit. The tests drive the same steps with a fake manager. Not checked: a reboot, lingering on, `--enable-linger`, `--force` against a real manager, another systemd version, a user manager without the memory controller, and a build installed through npm.

## `reload`

```console
$ sysora reload [--timeout <DURATION>]
```

Asks the running agent to read its configuration again, waits until the agent reports the result, and prints it. The agent is found as [`stop`](#how-the-agent-is-found) finds it, through the process id in the status file, so it needs `[status] enabled = true` and the same `--config` as the agent for `status.path`. A process that is not the agent is never signalled. It sends SIGHUP to that one process and waits, checking every 50 milliseconds, until the `reload` section of the status file shows a newer attempt. `--timeout` is how long to wait, `10s` by default.

The agent reads its own file again, the one it started with, and not the file that `reload` was given. Which tables a reload applies and which need a restart is in [Reloading the configuration](configuration.md#reloading-the-configuration). These are the answers of a real agent that ran on one host with a one second interval:

```console
$ sysora reload --config sysora.toml
The agent (pid 777047) already runs this configuration, nothing was applied.
$ sysora reload --config sysora.toml
Reloaded the configuration of the agent (pid 777047). Applied: schedule, budget.
These sections changed and need a restart to take effect: store.
$ sysora reload --config sysora.toml
error: the agent (pid 777047) did not apply the new configuration and keeps running on the previous one: cannot write to /proc/1/nope/records.jsonl: No such file or directory (os error 2)
```

| The agent | What `reload` prints | Exit |
| --- | --- | --- |
| Applied the reload | `Reloaded the configuration of the agent (pid N). Applied: <tables>.` and, when other tables differ, `These sections changed and need a restart to take effect: <tables>.` | 0 |
| Found nothing to apply | `The agent (pid N) already runs this configuration, nothing was applied.` | 0 |
| Rejected the reload | `error: the agent (pid N) did not apply the new configuration and keeps running on the previous one: <reason>` | 1 |
| Did not answer in time | `error: the agent (pid N) was asked to reload and did not report a result within 10s` | 1 |
| Exited before it answered | `error: the agent (pid N) exited before it reported the result of the reload` | 1 |
| Is not running, or there is no status file | A line that says so, and nothing is signalled | 1 |
| Cannot be verified | `error: cannot tell whether the agent that updates <path> is running here: <reason>` | 1 |

A file that does not parse or validate is refused by `reload` itself, with the same error as `config check`, before anything is sent. A reason that only the agent can find, such as a sink that cannot be opened or a model pack that does not verify, comes back as a rejection. A rejection is also in the log of the agent, in `agent.reload_failures_total`, in the finding `agent.reload_failed` and in the `reload` section of the status file.

- **Another user's process.** When the signal is refused because the process belongs to another user, it exits 1 with `error: not allowed to signal process <pid>: it belongs to another user, run this command as that user or as root`. **Verify.** The refusal is derived from the error that `kill` returns, and no signal was sent to a process of another user.
- **A service manager.** The unit has `ExecReload=/bin/kill -HUP $MAINPID`, so `systemctl reload sysora` does the same. **Verify.** It was not run against a real systemd.
- **It only signals.** It never kills the agent and sends no signal other than SIGHUP.

## `incidents`

```console
$ sysora incidents [ID] [--all] [--since <DURATION>] [--records <PATH>]... [--limit <COUNT>] [--format text|json]
```

Lists the incidents that the agent has opened, or, when it is given an id, shows that incident with its members, its timeline and the findings behind it. An [incident](observers.md#incidents-and-cooldown) groups the findings of one domain. The command collects nothing and starts no agent. It reads what the agent wrote.

It reads two kinds of source:

- **Records files.** The files of the file sinks in `[[sinks]]`, or the files that `--records` names, which replace them. Each file is read with the files rotated from it, `<path>.1`, `<path>.2` and so on, oldest first, until a number is missing, up to 64. Only `incident` and `finding` records are used. A line that cannot be read, that is longer than 4 MiB, or that has a newer schema than this build reads is skipped and counted.
- **The status file.** When `[status] enabled` is `true` and the file exists, the open incidents in it are added. With no file sink, it is the only source.

An incident has the state of its newest event, so one that opened in a records file and resolved later is `resolved`. When the same id is in both sources, the newest update wins.

| Option | Default | Meaning |
| --- | --- | --- |
| `ID` | none | Show this incident in detail. It conflicts with `--all`, `--since` and `--limit`. |
| `--all` | off | Also list the resolved incidents. It conflicts with `ID` and `--since`. |
| `--since <DURATION>` | none | Also list the incidents that were resolved within this time, such as `30m` or `2h`. It conflicts with `ID`. |
| `--records <PATH>` | the file sinks | A records file to read. It can be given more than once. |
| `--limit <COUNT>` | `50` | The most incidents to list, at least 1. It conflicts with `ID`. |
| `--format <FORMAT>` | `text` | `text` or `json`. |

A conflict between two options is a usage error with exit 2. The values here are examples.

With an id, the text output also has one `case` line for each case file that an [investigation](investigation.md) wrote for the incident, and the JSON object has an `investigations` array, which is left out when there are none. Case files are read from `investigation.cases_dir`.

### The list

Without options it lists the open incidents, the newest first. Each line has the columns below. With `--all`, or with `--since` for the recently resolved ones, the resolved incidents join the list:

```console
$ sysora incidents --config /home/me/sysora.toml
ID                    DOMAIN  SEVERITY  PEAK     STATE  OPENED                LASTED  ACTIVE
memory-1797281689574  memory  warning   warning  open   2026-12-14 20:54:49Z  4s      1
$ sysora incidents --all --config /home/me/sysora.toml
ID                    DOMAIN  SEVERITY  PEAK     STATE     OPENED                LASTED  ACTIVE
memory-1797281689574  memory  warning   warning  resolved  2026-12-14 20:54:49Z  23s     0
```

- **ID.** The domain and the opening time in Unix milliseconds.
- **SEVERITY and PEAK.** The severity now, and the highest one the incident reached.
- **STATE.** `open` or `resolved`.
- **OPENED.** The opening time in UTC.
- **LASTED.** From the opening to the resolution, or to now for an open incident.
- **ACTIVE.** The members that have not cleared.

With nothing to list it prints `No open incidents.`, or `No incidents.` when `--all` or `--since` is set, and exits 0. `--limit` cuts the list and says `note: <N> more not shown, raise --limit to see them` on stderr.

With `--format json` the list is one array of incident objects, written with indentation. Times are in Unix milliseconds, and `resolved_at` is `null` while the incident is open:

```json
[
  {
    "id": "memory-1797281689574",
    "domain": "memory",
    "severity": "warning",
    "peak_severity": "warning",
    "opened_at": 1797281689574,
    "updated_at": 1797281689574,
    "resolved_at": null,
    "members": [
      {
        "finding": "threshold/memory.high_usage/mem.used_percent",
        "rule": "memory.high_usage",
        "metric": "mem.used_percent",
        "labels": {},
        "severity": "warning",
        "summary": "Memory usage is high: mem.used_percent is 95 (above 90)",
        "since": 1797281689574,
        "cleared_at": null,
        "occurrences": 1,
        "last_raised_at": 1797281689574
      }
    ]
  }
]
```

### One incident

With an id it prints the incident in four parts:

```console
$ sysora incidents memory-1797281689574 --config /home/me/sysora.toml
incident memory-1797281689574
  domain    memory
  state     resolved at 2026-12-14 20:55:12Z after 23s
  severity  warning now, warning at its worst
  members   1 seen, 0 active

members
  SEVERITY  SINCE                 CLEARED               TIMES  FINDING                                       SUMMARY
  warning   2026-12-14 20:54:49Z  2026-12-14 20:55:02Z  1      threshold/memory.high_usage/mem.used_percent  Memory usage is high: mem.used_percent is 95 (above 90)

timeline
  AT                    EVENT     SEVERITY  ACTIVE
  2026-12-14 20:54:49Z  opened    warning   1
  2026-12-14 20:55:02Z  updated   warning   0
  2026-12-14 20:55:12Z  resolved  warning   0

evidence
  2026-12-14 20:54:49Z  raised   warning   threshold/memory.high_usage/mem.used_percent
      threshold=90, value=95
      window of mem.used_percent from 2026-12-14 20:54:49Z to 2026-12-14 20:54:49Z, 1 points
  2026-12-14 20:55:02Z  cleared  warning   threshold/memory.high_usage/mem.used_percent
      value=40
      window of mem.used_percent from 2026-12-14 20:55:02Z to 2026-12-14 20:55:02Z, 1 points
```

- **The header.** The domain, whether the incident is open or resolved and since when, the severity now and at its worst, and how many members it has seen and how many are still active.
- **members.** Each finding that joined the incident, with the time it joined, the time it last cleared (`-` while it is active), how many times it was raised (`TIMES`), its id and its summary. A finding that clears and comes back inside the `cooldown` stays one member, and `TIMES` counts the returns.
- **timeline.** Each `opened`, `updated` and `resolved` event that the records hold, with the severity and the number of active members after it. It shows 1,000 events at most, and then says `<N> later events are not listed`.
- **evidence.** The findings of the members from the opening to the resolution, with the values that they carry and the windows of data that they were based on. It shows 1,000 findings at most, and then says `<N> more findings are not listed`.

The timeline and the evidence come from the records files. Without them, the command prints the header and the members, which the incident itself carries, and says `note: no records of this incident were found, so only its current state is shown`.

With `--format json` the output is one object with `incident`, `timeline`, `timeline_dropped`, `findings` and `findings_dropped`. The two `dropped` fields count what the limits cut.

### Notes, errors and exit codes

The command exits 0 whenever the read worked, with or without incidents, and whether or not some are open. It does not use the exit code to say that an incident is open. The notes go to stderr and start with `note:`:

| Note | When |
| --- | --- |
| `<N> lines of the records could not be read and were skipped` | A records file has lines that could not be used. |
| `there is nothing to read incidents from: no status file at <path> and no records file` | No records file exists, and the status file is off or missing. |
| `resolved incidents are only kept in a records file, and there is none: add a file sink to the configuration or pass --records PATH` | `--all` or `--since` was given, and no file sink is configured. |
| `resolved incidents are only kept in a records file, and there is none: the configured file sink has not been written yet` | `--all` or `--since` was given, and the file of the sink does not exist yet. |
| `the agent is not reporting, so the open incidents are the last ones it wrote` | The status file holds open incidents, but its agent has stopped or is stale. |
| `the status file was not used: <error>` | The status file exists and cannot be read. |

Two cases are errors with exit 1:

- An id that no source knows: ``error: no incident has the id <id>, `sysora incidents --all` lists the ones that are known``. The lookup includes the resolved incidents.
- A `--records` file that does not exist: `error: cannot read <path>: no such file, or not a regular file`. A file sink of the configuration that has not been written yet is not an error.

### What it does not do

- It does not know that an agent stopped while an incident was open. No event closes that incident, and the next agent opens its own incidents with new ids, so the old one stays `open` in the records and its `LASTED` keeps growing. The status file is the better source for the incidents of the agent that runs now, and [`sysora status`](#status) lists them.
- It lists incidents and the findings of their members. A finding that joined no incident is not shown.
- It closes, acknowledges and changes nothing. It never writes to the files that it reads.

## `diagnose`

```console
$ sysora diagnose [--rounds <COUNT>] [--interval <DURATION>] [--format text|json]
```

Runs a short, bounded, read-only check of this host and prints what the observers found. It runs an agent in memory for a few rounds, prints the report, and exits. It needs no agent that runs, starts no process and writes nothing: the sinks, the status file and the recorder of the configuration are off for the run, so a sink that cannot be opened does not stop it. Everything else in the configuration applies: `[paths]`, `[collectors]`, `[observers]` and `[models]`.

| Option | Default | Meaning |
| --- | --- | --- |
| `--rounds <COUNT>` | `6` | Rounds to run, from 2 to 3600. It is at least 2 because rates need two readings. |
| `--interval <DURATION>` | `1s` | Time between two rounds, at least `1s`. |
| `--format <FORMAT>` | `text` | `text` or `json`. |

A value out of range is a usage error with exit 2, as in `invalid value '1' for '--rounds <COUNT>': 1 is not in 2..=3600`.

The run takes `(rounds - 1) × interval`, so the defaults take 5 seconds. `store.stale_after` is raised to three intervals when it is lower, because the configuration requires at least that.

### Reading the report

The values here are examples, from a host whose root file system is almost full.

```text
sysora diagnose: 6 rounds, 1s apart, 5s in all
environment  bare metal host
collectors   13 healthy, 0 degraded, 0 unavailable
models       no pack at /usr/share/sysora/models

findings active at the end (2)
  SEVERITY  DOMAIN   RULE                     SUMMARY                                                                                                          EVIDENCE
  critical  storage  storage.filesystem_full  Filesystem is nearly full: fs.used_percent{device="/dev/nvme0n1p1",fstype="ext4",mount="/"} is 98.57 (above 95)  threshold=95, value=98.566
  warning   memory   memory.swap_usage        Swap usage is high: swap.used_percent is 50.44 (above 50)                                                        threshold=50, value=50.443

open incidents
  ID                     DOMAIN   SEVERITY  PEAK      OPEN FOR  ACTIVE
  memory-1797281513711   memory   warning   warning   3s        1
  storage-1797281513711  storage  critical  critical  3s        1

where the load is, as of the last round
  memory by cgroup (working set)
       2.4 GiB  self
  cpu by cgroup
    0.06 cores  self
  filesystems by use
       98.567%  /
        0.576%  /boot/efi
  disks by busy time
          0.3%  nvme0n1
            0%  sda
            0%  zram0
  pressure (some, avg10)
         3.29%  cpu
         0.39%  memory
         0.19%  io

not assessed
  SOURCE    STATE        SIGNALS  REASON
  limits    unsupported  1        not_present: fs.file-max is unlimited, so the file table has no fill level
  pressure  unsupported  4        undefined_by_kernel: the kernel documents full cpu pressure as undefined at the system level and prints zeros only for compatibility

observers
  NAME       RUNS  FINDINGS  FAULTS  EVALUATED  INSUFFICIENT  UNAVAILABLE  LAST    STATE
  threshold  6     2         0       241        5             5            226 us  active
  forecast   6     0         0       0          24            0            10 us   active
  anomaly    6     0         0       0          24            5            10 us   active

limits
  This is a bounded run of 6 rounds. Detectors that need a longer history report as insufficient, so a quiet report does not show that the host is healthy.
  It lists what the observers saw and where load sits. It is not a root-cause analysis: no model reasons over the findings yet.
```

- **Header.** The rounds, the interval, and the time from the first round to the last. That time is rounded to the nearest second when it is one second or more, so six rounds one second apart show `5s`. The JSON output has the exact time in `elapsed_millis`.
- **environment, collectors and models.** What detection found, how many collectors are `healthy`, `degraded` and `unavailable` with one line for each of those that are not healthy, and the model pack, as in [`status`](#status).
- **findings active at the end.** The findings that were raised and not cleared when the last round ended, the most severe first, with the values they carry. A finding that was raised and cleared during the run is not listed. With none, it says `none`.
- **open incidents.** The incidents that are open at the end, with how long each has been open, as in `status`.
- **where the load is.** Five rankings with up to five entries each: memory by cgroup (the working set), CPU by cgroup, file systems by use, disks by busy time, and pressure (`some`, `avg10`). Only series that the last round updated count. A ranking with none says `none measured`, which is what a disabled collector gives. The cgroups are the ones that [`collectors.cgroup`](configuration.md#collectorscgroup) measures. By default that is only the cgroup of the process itself, `self`, so the two rankings by cgroup have one entry until `paths` lists more.
- **not assessed.** The sources and signals that are not `available`, grouped by source, state and reason, with how many signals each group has. It says `every source is available` when there are none.
- **observers.** The same table as in `status`.
- **limits.** What the report cannot say. It adds `The run was interrupted after <N> of <M> rounds.` for an early stop, and `Rates need two rounds, so CPU, disk and network rates are missing.` when fewer than two rounds ran.

With `--format json` the output is one object with `run`, `status`, `findings`, `hotspots` and `limits`. `run` has `requested_rounds`, `completed_rounds`, `interval`, `elapsed_millis` and `interrupted`. `status` is the status report that the agent in memory would write, with the fields of `sysora status --format json`. `findings` has the findings that are active at the end, with the fields of a finding in the [records](observers.md#records), without the header and the `resource`. `hotspots` has the five rankings, each a list of `subject`, `value` and `quantity`, which is `bytes`, `cores` or `percent`. `limits` has the sentences of the text report.

```json
{"requested_rounds":6,"completed_rounds":6,"interval":"1s","elapsed_millis":4999,"interrupted":false}
```

### Stopping early

SIGINT and SIGTERM end the wait between two rounds. `diagnose` then prints the report of the rounds that ran, with `interrupted after <N> of <M> rounds` in the header and `"interrupted": true` in the JSON, and exits 130. At least one round always runs.

### Exit codes

`diagnose` exits 0 when the run is complete, whatever it found: findings do not change the exit code. It exits 130 when it was stopped early, 1 when the configuration is invalid or the agent cannot be built from it, and 2 for a usage error.

### What it does not do

- It does not find a root cause. No model reasons over the findings yet, and the report says so.
- It does not show that a host is healthy. A few rounds are too short for the detectors that need history, which report `INSUFFICIENT`, and a quiet report only says that the observers saw nothing in that time.
- It writes no records, no status file and no trace, and it does not read the status file of an agent that runs.

## `run`

```console
$ sysora run --config /etc/sysora/sysora.toml
```

Runs the agent: collect, observe, publish, write the status file, and wait for the next round. It stops on SIGINT or SIGTERM. On the way out it flushes the sinks, writes a final status with `running` set to false, and exits 0. A configuration that is invalid, or a sink that cannot be opened, stops it before the first round with exit 1. On SIGHUP it reads the configuration again, see [`reload`](#reload). The agent also stops itself, with exit 1, when the [governor](budgets.md#the-governor) finds its memory still at the hard cap after three windows at the safe level. The final status then has `running` set to false and the reason in `stopped_reason`, and a supervisor that restarts on failure, as the systemd unit and the DaemonSet do, starts a fresh agent.

Records go to stdout, or to the sinks in `[[sinks]]`. Logs go to stderr. A start looks like this in the `text` format:

```text
2026-12-11T16:07:40.073266Z  INFO no model pack found, running with the statistical observers only dir=/usr/share/sysora/models
2026-12-11T16:07:40.073520Z  INFO the agent started version="0.1.0-dev" interval=10s environment=bare metal host observers=3 sinks=1
```

With `format = "json"`, each log is one object with `timestamp`, `level` and `fields`, and the message is in `fields.message`. `observers` counts the observers in the pipeline: 3 with the default rules and no loaded model, which are threshold, forecast and anomaly. The shift detector, once it has a rule, each loaded model and each observer that a program embedding the agent adds count too, and a detector that is disabled or has no rules does not. A round that takes longer than the interval is logged, and the missed rounds are skipped instead of run in a burst.

## `snapshot`

```console
$ sysora snapshot [--wait <DURATION>] [--format text|json] [--match <PREFIX>]
```

Collects the metrics twice, `--wait` apart, and prints the second round. The first round only primes the counters, so the second one has the rates and percentages that need two readings. It does not start an agent and does not write a status file. It uses the `[paths]` and `[collectors]` of the configuration, so it also shows what a container or a restricted host would give the agent.

| Option | Default | Meaning |
| --- | --- | --- |
| `--wait <DURATION>` | `1s` | Time between the two rounds, such as `500ms` or `5s`. |
| `--format <FORMAT>` | `text` | `text` or `json`. |
| `--match <PREFIX>` | none | Keep only metrics whose name starts with the prefix. A prefix that matches nothing prints nothing and exits 0. |

The text format prints one series per line, sorted by name and labels, with the value and its unit. The values here are examples.

```console
$ sysora snapshot --match mem
mem.available_bytes  9.2 GiB
mem.total_bytes      15.6 GiB
mem.used_percent     41.026 %
$ sysora snapshot --match fs.
fs.avail_bytes{device="/dev/vda1",fstype="ext4",mount="/"}   41.3 GiB
fs.size_bytes{device="/dev/vda1",fstype="ext4",mount="/"}    78.7 GiB
fs.used_percent{device="/dev/vda1",fstype="ext4",mount="/"}  47.5 %
```

The json format prints one object per line, with the metric name, its unit and kind, the labels, the value and the time in Unix milliseconds:

```json
{"metric":"load.1m","unit":"count","kind":"gauge","labels":{},"value":0.42,"at":1760000000000}
```

A collector that fails is reported on stderr as `collector <name> failed: <reason>`. A collector whose data source does not exist is silent here, and `sysora doctor` lists it. The metric names are in [Observability](observability.md#what-the-v01-agent-collects).

## `status`

```console
$ sysora status [--format text|json]
```

Reads the status file written by a running agent, at `status.path`, and prints it. An agent writes the file only when `[status] enabled` is `true`, which is the default. With `--format json` it prints the whole report as JSON, which includes `pid`, the process id of the agent that wrote the file. [`stop`](#agent-stop-and-stop) uses it to find the agent. The text format does not show it, and a file written by an earlier version does not have it. The command exits 1 when the file is missing or unreadable, with a message such as `error: cannot read /run/sysora/status.json: No such file or directory (os error 2)`, and when it is not a valid status file, with `error: <path> is not a valid status file: <cause>`.

### Reading the status

The values here are examples.

```text
sysora 0.1.0-dev, running, updated 4s ago
rounds       412 every 10s (last: 134 samples, 6.358 ms, 0 findings)
environment  aws virtual machine, kubernetes pod sysora-agent-x7k2p in namespace sysora on node ip-10-0-3-17 (containerd)
models       no pack at /usr/share/sysora/models
sinks        stdout ok
recorder     412 rounds, 904.5 KiB written to /var/lib/sysora/trace.jsonl
store        134 series, 0 samples rejected

collectors
  NAME        STATE    RUNS  FAILURES  SAMPLES  LAST      ERROR
  memory      healthy  412   0         6        234 us
  vmstat      healthy  412   0         5        462 us
  pressure    healthy  412   0         18       129 us
  load        healthy  412   0         4        50 us
  uptime      healthy  412   0         1        16 us
  cpu         healthy  412   0         9        148 us
  filesystem  healthy  412   0         14       1.775 ms
  disk        healthy  412   0         22       810 us
  network     healthy  412   0         18       590 us
  tcp         healthy  412   0         5        125 us
  limits      healthy  412   0         4        84 us
  cgroup      healthy  412   0         14       386 us
  process     healthy  412   0         4        178 us

capabilities
  SOURCE    SIGNAL                                   STATE        FOR  REASON
  pressure  pressure.full_avg10{resource="cpu"}     unsupported  1h   undefined_by_kernel: the kernel documents full cpu pressure as undefined at the system level and prints zeros only for compatibility

observers
  NAME       RUNS  FINDINGS  FAULTS  EVALUATED  INSUFFICIENT  UNAVAILABLE  LAST    STATE
  threshold  412   0         0       19364      0             0            587 us  active
  forecast   412   0         0       1236       2472          0            46 us   active
  anomaly    412   0         0       9888       2472          0            43 us   active

open incidents
  none
```

- **Header.** The version and the state. `running` means the file is younger than three intervals. `stale` means the agent has not written for longer, and `stopped` means it wrote a final status on the way out.
- **rounds.** How many rounds have run, the interval, and what the last round produced: samples, how long it took, and findings.
- **environment.** What detection found, offline. See [deployment.md](deployment.md#cloud-notes).
- **models.** `disabled`, `no pack at <dir>`, `invalid pack at <dir>: <error>`, or `N loaded, M rejected, X of Y in use`, followed by one `rejected <id>: <reason>` line per rejected model.
- **calibration.** Only when `models.calibration = "host"`. A summary such as `host, 1 learned, 2 warming, the slowest at 31%, findings held back`, then one line per model output. A warming output says `nano-memory warming 31% (26784 of 86400 s observed, 2678 readings), findings are held back`. A learned one says `nano-memory learned p99 0.920 (limit 0.920), pack warning 0.990, 12 held back`, which puts the quantile learned on this host next to the pack threshold, and ends with `cannot alert: the limit is above 1` when the limit leaves no room. A saved state that was ignored, or that could not be saved, is listed with its reason. See [Calibrating a model per host](observers.md#calibrating-a-model-per-host).
- **sinks.** Each sink and whether its last delivery worked, `ok` or `failing`.
- **recorder.** Only when `recorder.enabled` is true: the rounds written, the bytes and the path of the trace, with `failing` and the number of errors when it cannot write. See [Recording and replay](recording.md).
- **store.** Series held, and samples refused because of the series limit, a non-finite value or an out-of-order timestamp.
- **collectors.** `healthy`, `degraded` (failing, and skipped for a growing number of rounds, up to 32) or `unavailable` (the data source is missing or cannot be read, and the collector has never worked), with the number of runs and failures, the samples of the last run, how long it took, and the last error.
- **capabilities.** Every source or signal that is not `available`, with its state (`degraded`, `unsupported`, `denied`, `disabled` or `stuck`), how long that has held and the reason code with its detail. It says `every source is available` when there is nothing to list. A collector that the configuration leaves out is `disabled`. The JSON report has the whole registry.
- **observers.** Rounds run and findings produced per observer, and whether it is `active` or `disabled` after repeated faults. `EVALUATED`, `INSUFFICIENT` and `UNAVAILABLE` count the series evaluations of each outcome: a series with too little history, or with data that is stale, is counted and its finding is held, not cleared. A model appears as `model:<id>`.
- **reload.** Only after the agent was reloaded: the attempts, how many were rejected, the result of the last one with its time, the reason of a rejection, and the tables that need a restart.
- **stopped.** Only when the governor stopped the agent: `stopped by the governor: <reason>`.
- **governor.** The level (`normal`, `conserve`, `minimal` or `safe`), how long it has held, the windows measured with their size in rounds, and the level changes since the start. At a level other than normal the next line is the reason. `last window` is the use over budget of the last window: the CPU with its percentage of a core, the memory, the mean round against its limit and the fullest queue. `not measured: cpu and memory` appears when the agent cannot read its own `/proc/self` files, and `stopped by the governor: the models` when the level stopped the models. With the governor turned off the line says `off, budget.governor is false`, and a file from an agent without a governor says `not reported by this version of the agent`.
- **schedule.** Each source with its cost class, its multiple of the interval (`EVERY`), the period that results, and `runs`. A source that is paused shows `paused by governor: <reason>` and a dash for the multiple and the period, never a period of zero.
- **flow.** The queue of each sink: the records waiting of its capacity, the highest depth reached, and the records enqueued, delivered, dropped, the failed batches, the records abandoned when stopping, and the latency of the last batch, with a dash before the first delivery.
- **stages.** The wall time of the last round for each of its five stages, and the exponential average of the CPU that the stage used, as a share of one core.
- **caps.** Every cap with its limit and the items it refused or left out so far.
- **open incidents.** Each open incident with its domain, current and peak severity, how long it has been open, and how many of its findings are still active.

The new sections are in the text format only for an agent that reports them, and the JSON report has all of them as the fields `governor`, `schedule`, `flow`, `stages`, `caps` and `stopped_reason`.

## `health`

```console
$ sysora health
```

A probe for containers and Kubernetes. When the status file is younger than three intervals and the agent is running, it prints nothing and exits 0. Otherwise it prints one line on stderr and exits 1. It opens no port and makes no network call.

```text
unhealthy: the status file was last updated 2m ago
```

| Reason | Message |
| --- | --- |
| the file cannot be read | `unhealthy: cannot read <path>: <cause>` |
| the file is not a valid status file | `unhealthy: <path> is not a valid status file: <cause>` |
| the file is stale | `unhealthy: the status file was last updated <age> ago` |
| the agent has stopped | `unhealthy: the agent has stopped` |
| the status file is disabled | `unhealthy: the status file is disabled in the configuration, so health cannot be known` |

The probe has to read the same `status.path` and the same configuration as the agent. [deployment.md](deployment.md#health-probes) shows it in a systemd host, in Docker and in Kubernetes.

## `doctor`

```console
$ sysora doctor
```

Checks the configuration, detects the environment, runs every collector once, and looks at the model pack, the status file and the sinks. It exits 1 when a check fails, and 0 otherwise, so warnings do not fail it. It makes no network call.

### Reading the report

The values here are examples.

```text
[info] configuration         built-in defaults, no file found, `sysora init` creates one
[ ok ] environment           aws virtual machine
[ ok ] collector memory      6 samples
[ ok ] collector vmstat      1 samples
[ ok ] collector pressure    18 samples
[ ok ] collector load        4 samples
[ ok ] collector uptime      1 samples
[ ok ] collector cpu         3 samples
[ ok ] collector filesystem  14 samples
[ ok ] collector disk        ready, rates start on the second round
[ ok ] collector network     2 samples
[ ok ] collector tcp         1 samples
[ ok ] collector limits      4 samples
[ ok ] collector cgroup      13 samples
[ ok ] collector process     3 samples
[info] models                no pack at /usr/share/sysora/models, the agent runs on its statistical observers only
[info] status                no status file at /run/sysora/status.json, the agent is not running
[info] sinks                 stdout

14 passed, 4 informational, 0 warnings, 0 failures
```

| Tag | Meaning |
| --- | --- |
| `[ ok ]` | The check passed. |
| `[info]` | A fact, not a problem. For example, a collector whose data source does not exist here, such as `cgroup` on a host without cgroup v2, shows its reason as `info`. So does a missing model pack, as in a build from source before `models install`: the agent then runs on its statistical observers alone. So does the `configuration` line when no configuration file exists: the agent then runs on its built-in defaults, and the line points to [`sysora init`](#init). |
| `[warn]` | Something to look at: a degraded collector, a model that the loader rejected, a stale or unreadable status file, no sink configured. |
| `[FAIL]` | The agent cannot do its job: no collector has a data source (usually `/proc` is not mounted where `paths.proc` points), or the model pack is present but its manifest is invalid. |

With `models.calibration = "host"`, `doctor` also prints a `calibration` line (`[info]`) with the warm-up, the quantile, the margin and the state file. For a running agent it adds a `calibration <model>` check for each model output: `[info]` while it is warming, `[ ok ]` once learned, `[warn]` when its limit is above 1 so it cannot alert, and a `calibration state` check, `[warn]` when the saved state was ignored or could not be saved. When the status file shows an agent that is running, `doctor` adds what the agent says about itself: a `governor` check (`[ ok ]` at the normal level, `[warn]` with the level, how long it holds and the reason at any other, `[info]` when it is off), a `governor measurements` warning when the agent cannot measure its own CPU or memory, one `source <name>` warning for each paused source with who paused it and why, one `sink <name>` warning for a sink that dropped records, abandoned records or failed batches, and one `cap <name>` warning for each cap that refused or left out items. A stopped agent that stopped itself shows a `governor` warning with the reason. After a reload, a `reload` check is `[ ok ]` when the last reload was applied or found nothing to change, and `[warn]` when it was rejected, with the reason, or when the file differs from what runs in tables that need a restart. None of them fails the command, because a degraded agent is protecting itself and is still observing.

When a configuration file was found, the first line is `[ ok ]` and names it, as in `valid (/home/me/.config/sysora/sysora.toml)`. A file that exists and is invalid fails the command before the report. The collectors run once, so rate metrics have no value yet and `disk` says so. The `environment` line is what detection found. [deployment.md](deployment.md#cloud-notes) explains it for AWS, GCP and Azure.

## `config check`, `config show` and `config schema`

```console
$ sysora config check
configuration is valid (/etc/sysora/sysora.toml)
$ sysora config show
```

`config check` validates the configuration and names where it came from: a file, or `built-in defaults`. It exits 1 with the reason when the configuration is invalid. `config show` prints the effective configuration, the file merged over the defaults, as TOML. Feed the output back to `config check` and it is valid. See [How the file is loaded](configuration.md#how-the-file-is-loaded).

`config schema` prints the JSON Schema (draft 2020-12) of the file, 29,924 bytes, and reads no configuration. It is the schema that [Checking a configuration](configuration.md#checking-a-configuration) describes.

## Model providers

The commands of this section exist only in a build with the `intelligence` feature of `sysora-cli`. The default build, and so the binary that runs on a monitored host, does not contain them: `sysora --help` there lists no `provider` command and `sysora init` says so. They read and write `providers.toml`, described in [configuration.md](configuration.md#the-providers-file).

```console
$ sysora config provider add cloud --kind anthropic --class external --model claude-model \
    --api-key env:ANTHROPIC_API_KEY --context-window 200000
Added provider cloud (/home/me/.config/sysora/providers.toml)
$ sysora config provider list
$ sysora config provider show cloud
$ sysora config agent set diagnosis --provider cloud --max-output-tokens 512
$ sysora provider test cloud
```

| Option | Where | Meaning |
| --- | --- | --- |
| `--providers PATH` | every command, or `SYSORA_PROVIDERS` | The providers file. Without it the user file is used, then `/etc/sysora/providers.toml`. Root never reads the user file |
| `--kind`, `--class`, `--model` | `config provider add` | `openai`, `ollama`, `anthropic`, `bedrock` or `gguf`; `local`, `private` or `external`; the model name, or the alias of a GGUF model. Asked for on a terminal when missing, required otherwise |
| `--endpoint`, `--region`, `--context-window`, `--max-sensitivity`, `--timeout-seconds` | `config provider add` | Fields of the entry, as [configuration.md](configuration.md#the-providers-file) lists them |
| `--api-key`, `--access-key-id`, `--secret-access-key`, `--session-token` | `config provider add` | A reference: `env:NAME`, `file:/path` or `credential:NAME`. A literal key is refused and never printed |
| `--binary`, `--model-file`, `--model-sha256` | `config provider add` | The `llama-server` binary, the GGUF file and its digest, which is computed from the file when missing |
| `--replace`, `--dry-run`, `--non-interactive` | `config provider add` | Replace an entry of the same name, print the file and write nothing, ask nothing |
| `--provider`, `--model`, `--max-input-tokens`, `--max-output-tokens`, `--session-tokens`, `--fallback NAME`, `--dry-run` | `config agent set` | The provider of the role, a model that replaces the provider's, the budgets and an ordered, repeatable list of fallbacks |
| `--json` | `list`, `show`, `config agent show`, `provider test` | Print JSON |
| `--no-request` | `provider test` | Check health, discovery and the gate, and send no request |
| `--dry-run` | `config provider remove` | Show the result and write nothing |

Every write is atomic, keeps the previous file as a backup next to it and reads the result back before it replaces anything. An entry is validated, and the gateway for it is built, before the file is written, so a provider that the file would refuse is not saved. `remove` refuses a provider that a role uses.

`add` without `--kind` on a terminal asks the questions of the setup: the kind, the data class, the model, the endpoint and where the credential comes from. A typed key is read without echo, written to a file that only its owner can read in a `credentials` directory next to the providers file and saved as a `file:` reference. With `--dry-run` nothing is stored.

### `provider test`

For each provider (all of them without a name) it prints the health and its latency, whether the model is offered, the context window and where that figure came from, the discovery error if there was one, what the egress gate would allow at each sensitivity, and the result and latency of a tiny request. It exits 0 when every health check passes and every request that was sent succeeds, and 1 otherwise. A provider whose health cannot prove that the model exists, such as Bedrock, says that the availability is unknown. The key is never printed, and an error that carries it is redacted first.

### `init`

After its own questions, and only when the setup succeeded and was not a dry run, `init` in a build with the feature asks whether to set up a model provider and runs the same questions as `config provider add`. The default answer is no. `init --non-interactive` writes `sysora.toml` only. A golden file test pins the output of `init --non-interactive --dry-run` ([`tests/golden`](../crates/cli/tests/golden)).

### `config check`

With the feature, `config check` also validates the providers file when one is found, and builds the gateway it describes without any network access and without reading a secret.

### What it does not do

It does not detect local servers, does not test a provider when it is added, does not offer the system keyring and does not ask for the role of the installation. See [agent-runtime.md](agent-runtime.md#the-command-line).

## `models list`, `models verify` and `models install`

```console
$ sysora models list
$ sysora models verify
```

These two read the pack in `models.dir`. [`models install`](#models-install) puts a pack there.

`models list` loads the pack inside `models.memory_budget_mb`, at `agent.interval`, the way the agent does, and shows each model with its tier, domain, architecture, mode (`active` or `shadow`), version, number of parameters, memory, and state, `loaded` or `rejected: <reason>`, then how much of the budget is in use. It exits 0 when the pack is missing, saying `no model pack at <dir>`, and when models are rejected. It exits 1 when the manifest itself cannot be read or is invalid.

A model whose `interval_ms` is not `agent.interval` shows as `rejected: it was trained on readings 1000 ms apart but the agent samples every 10000 ms`. `sysora doctor` and the table that `models install` prints load the pack the same way, and `doctor` adds a line for each model in shadow mode.

`models verify` checks the SHA-256 digest of every model file against the manifest, and prints `ok <id>` or `rejected <id>: <reason>` for each. It does not judge the interval. It exits 1 when any model is rejected, and when the pack is missing.

It also checks the signature of the manifest against the keys that the build trusts, which are the project key that the binary carries and `trust.keys`, see [`trust`](configuration.md#trust). A pack with no signature prints nothing more unless `trust.require_signed_models` is set. Otherwise the last line is `signature ok       key <id>`, `signature rejected: <reason>`, `signature missing: <reason>` or `signature present, not checked: trust.keys lists no key`, and the command exits 1 for a rejected or missing one. The last of these cannot happen in a build that carries a project key, because its key ring is never empty.

The values here are those of the pack in [`models/sysora-trained`](../models/sysora-trained/README.md), as `models install` puts it in `/usr/share/sysora/models`.

```text
sysora-trained 0.1.0 (/usr/share/sysora/models)
ID           TIER  DOMAIN   ARCHITECTURE  MODE    VERSION  PARAMETERS  MEMORY    STATE
nano-memory  nano  memory   mlp           active           9985        39.2 KiB  loaded
nano-cpu     nano  cpu      mlp           active           5377        21.2 KiB  loaded
nano-io      nano  storage  mlp           active           2113        8.5 KiB   loaded
69.0 KiB of 100.0 MiB in use
```

An install from npm or from the container image carries the pack `sysora-trained` from `0.1.0-alpha.3`, and both commands show its three models. A release tarball carries it in `share/sysora/models` and a checkout of the repository in `models/sysora-trained`, and until [`models install`](#models-install) copies it into the model directory both commands report that there is no pack. [observers.md](observers.md#the-model-pack) describes the format and the reasons a model is rejected.

### `models install`

```console
$ sysora models install <DIR> [--force]
```

Verifies the model pack in `<DIR>` and copies it to `models.dir`. A pack is a directory with `manifest.toml` and the weight files that the manifest lists, see [the model pack](observers.md#the-model-pack).

| Option | Meaning |
| --- | --- |
| `<DIR>` | The directory of the pack. It is required, and its absence is a usage error. |
| `--force` | Replace a `models.dir` that already holds files. The old directory is kept as a backup. |

The command works in this order, and a step that fails ends it with exit 1 before it changes `models.dir`:

1. **Verify the pack.** It checks the SHA-256 digest of every model file against the manifest. A pack that does not verify is not installed. A directory without `manifest.toml` is not a pack.
2. **Check the signature.** It checks `manifest.toml.sig` against the project key and `trust.keys`, see [`trust`](configuration.md#trust). A signature that does not verify refuses the pack whatever `trust.require_signed_models` says, and a pack with no signature is refused only when that option is set.
3. **Check the target.** It refuses when `<DIR>` is `models.dir` itself, when `models.dir` is a file, and when `models.dir` holds files and `--force` is not given. An empty directory is filled without `--force`.
4. **Copy.** It copies `manifest.toml`, its signature when it has one, and the files that the manifest lists, and nothing else in `<DIR>`, to a staging directory next to `models.dir`, named `.<name>.installing-<pid>`. It creates the parent directory when it is missing. Files get mode 0644 and the directory 0755, whatever the source had, and each file is synced.
5. **Verify the copy.** It checks the digests again, on the copy.
6. **Put it in place.** It renames the staging directory to `models.dir`. With `--force` on a directory that holds files, it first renames the old directory to `<models.dir>.bak-YYYYMMDD-HHMMSS`, in UTC, as `init` does for a file.

It then prints the pack and the models in the form of `models list`. The pack in this example is the test pack of the repository, `ml/tests/fixtures/pack`, which has synthetic weights:

```console
$ sysora models install /home/me/pack --config /home/me/sysora.toml
Installed contract-fixture 0.0.1 (1 model) in /home/me/models
ID             TIER  DOMAIN  ARCHITECTURE  MODE    VERSION  PARAMETERS  MEMORY  STATE
nano-contract  nano  memory  mlp           active           78          624 B   loaded
624 B of 100.0 MiB in use
$ sysora models verify --config /home/me/sysora.toml
ok       nano-contract
```

When the pack is signed, the last line is `The manifest is signed by key <id>`. When `--force` replaced a directory, a line `Kept the previous pack as /home/me/models.bak-20261214-212615` follows the first line. When `models.enabled` is `false`, the line `models.enabled is false, so the agent does not load this pack` follows it.

The errors name the cause:

```console
$ sysora models install /home/me/pack --config /home/me/sysora.toml
error: /home/me/models already holds files, pass --force to replace them (a backup is kept)
$ sysora models install /home/me/damaged --config /home/me/sysora.toml
error: the pack does not verify, so nothing was installed: nano-contract: the digest does not match: expected b661cba2a3413a4b530420f16e0f633efccea231df939a0c97ea01366273cf66, found 7dc60f0dd26b8aa2db2698277d8ec2d2e7dee5675ad9429498a016d1054e0a1f
```

**Edge cases.**

- The install verifies the pack and does not load it. A model that the loader rejects, for example because it does not fit in `models.memory_budget_mb`, is still installed, and the table shows `rejected: <reason>` for it.
- A directory that the user cannot write ends with `error: cannot write in <dir>, run the command as a user who can or set models.dir to a directory you own: <cause>`.
- A source without a manifest ends with `error: cannot open the model pack: cannot read <DIR>/manifest.toml: No such file or directory (os error 2)`.
- The agent reads the pack once, when it starts. Restart it to use the new pack, see [Installing a model pack](deployment.md#installing-a-model-pack).

**What it does not do.** It does not decide who made a pack unless the pack is signed. The digests are in the pack's own manifest, so a pack whose files and manifest were both changed still verifies, and a pack with no signature installs unless `trust.require_signed_models` is set. It downloads nothing, [`models pull`](#models-pull) does. It does not restart the agent.


### `models pull`

```console
$ sysora models pull <SOURCE> [--revision <REVISION>] [--allow-host <HOST>]... [--trusted-key <KEY>]...
                     [--allow-unsigned --manifest-sha256 <SHA256>] [--cache-dir <DIR> [--offline]] [--force]
```

Fetches a pack, verifies it and installs it with the steps of [`models install`](#models-install). Nothing is fetched implicitly and nothing that is fetched is executed. The crate behind it, `sysora-registry`, is described in its [README](../crates/registry/README.md).

| Option | Meaning |
| --- | --- |
| `<SOURCE>` | `hf:owner/name` for Hugging Face, an `https://` base URL (`http://` only for a loopback address), a directory, or a `.tar`, `.tar.gz` or `.tgz` archive. |
| `--revision` | A commit id of 40 or 64 hexadecimal digits, or a version such as `1.2.3`. Required for `hf:` and URL sources, ignored for a directory or an archive. A branch name, `latest` and `HEAD` are refused. The files of a URL source are read from `<url>/<revision>/<file>`. |
| `--allow-host` | A host that a redirect may lead to besides the host of the source. Repeatable. Hugging Face serves large files from a different host, so a pull from `hf:` is expected to need it. **Verify:** this was never run against Hugging Face. |
| `--trusted-key` | A public key, `ed25519:` and 64 hexadecimal digits, that may sign this pack, in addition to `trust.keys`. Repeatable. |
| `--allow-unsigned` | Accept a pack with no signature when the manifest has the digest of `--manifest-sha256`. The two options go together, and `--allow-unsigned` is refused while `trust.require_signed_models` is set. A signature that is present and made by a key that is not trusted is refused with or without this option: pass that key with `--trusted-key`. |
| `--manifest-sha256` | The SHA-256 of the `manifest.toml` that is expected, in 64 hexadecimal digits. |
| `--cache-dir` | Keep a verified pack here, under a key made of the source and the revision, and reuse it. A restored copy is verified again, and a copy that fails is deleted. |
| `--offline` | Use the cache only. It needs `--cache-dir` and fails when the pack is not cached. |
| `--force` | As for `models install`. |

The steps, in order, with exit 1 and nothing installed when one fails: parse the source and refuse an unpinned revision; fetch the manifest (at most 1 MiB) and the signature (at most 1 KiB) into a staging directory next to `models.dir`, named `.<name>.pulling-<pid>`; apply the trust policy; check the size of every file that the manifest lists, before any of them is fetched, against `models.memory_budget_mb` (each file and the sum of all of them may not exceed it, and at most 64 files are allowed); fetch the files with the same limit enforced while they stream; check the digests; then run the steps of `models install`. A manifest may name only plain file names. A redirect is followed at most 3 times, only to an absolute `https` URL or an absolute path, never from `https` to `http`, never to a URL with user information, and only to the host of the source or an allowed host.

An archive is read by a strict reader that accepts regular files and directories only, and refuses links, devices, extended headers, absolute and `..` paths, duplicate names, bad checksums and more than the budget when decompressed.

The base `sysora` binary has no network code. The `registry-http` cargo feature adds the HTTP client, and a build without it pulls from a directory or an archive and answers a remote source with `this build has no network support`. The release tarballs and the container image are built without the feature. Measured on 2026-12-18 with `cargo build --release -p sysora-cli` on `x86_64-unknown-linux-gnu`: 5,051,648 bytes without the feature and 9,122,672 bytes with it, which is 4,071,024 bytes more. The `musl` builds were not tried with the feature: the TLS library needs a C compiler for that target, and a cross build in a scratch directory failed for lack of one.

The pack in this example is the unsigned test pack of the repository, `ml/tests/fixtures/pack`, pulled from a directory with the digest of its manifest. The directory names in the output are shortened. The model shows `rejected` because the pack was trained on readings 1000 ms apart and the agent here samples every 10 s, which is the same check that `models list` makes:

```console
$ sysora models pull /home/me/pack --allow-unsigned --manifest-sha256 ab99f51a8f5a90c74e71c740a895ee732ddfcf833c2faab93ec6a95e4c1e1108
Pulled /home/me/pack: 2 files, 1.5 KiB from local
manifest sha256  ab99f51a8f5a90c74e71c740a895ee732ddfcf833c2faab93ec6a95e4c1e1108
signature        none, accepted by the digest of the manifest
Installed contract-fixture 0.0.1 (1 model) in /home/me/models
ID             TIER  DOMAIN  PARAMETERS  MEMORY  STATE
nano-contract  nano  memory                      rejected: it was trained on readings 1000 ms apart but the agent samples every 10000 ms
0 B of 100.0 MiB in use
$ sysora models pull hf:example/pack --revision main
error: "main" is not a pinned revision: use a commit id of 40 or 64 hexadecimal digits or a version such as 1.2.3, never a branch name or `latest`
```

### `models keygen` and `models sign`

```console
$ sysora models keygen --out <FILE>
$ sysora models sign <DIR> --key <FILE>
```

These two make the signature that [`models verify`](#models-list-models-verify-and-models-install), [`models install`](#models-install), [`models pull`](#models-pull) and the agent check. They exist only in a build with the `sign` cargo feature (`cargo build --release -p sysora-cli --features sign`). The release binaries and the image do not have it, because a host only checks signatures and the feature keeps the signing code out of the agent.

| Command | Meaning |
| --- | --- |
| `models keygen --out <FILE>` | Make an Ed25519 key and write its private half to `<FILE>`, which must not exist: the command never overwrites a file. The file is created with mode 0600 and holds the 32 byte seed as 64 hexadecimal digits and a newline. The command prints the public key, written `ed25519:` and 64 hexadecimal digits, and the key id. |
| `models sign <DIR> --key <FILE>` | Sign the exact bytes of `<DIR>/manifest.toml` and write `<DIR>/manifest.toml.sig`, 128 hexadecimal digits and a newline, with mode 0644. It then checks the file it wrote against the key and removes it when that check fails. It prints the key id and never the private key. |

The manifest lists the SHA-256 of every weight file, so one signature covers the pack, and any edit of the manifest, even a trailing newline, needs a new signature. `models sign` refuses a key file that is a link, is not a regular file, can be read by other users, is larger than a key file can be or is not 64 hexadecimal digits, and a manifest of more than 1 MiB. It writes the signature through a temporary file and a rename.

The output of a run with a throwaway key, on a copy of `models/sysora-trained` without its signature:

```console
$ sysora models keygen --out ./demo.key
wrote the signing key to ./demo.key
public key  ed25519:a2558389385628fdb961767ce243f2dff3688ebd04dd4a02dfcd7bc0b201da69
key id      02eb3e3368880fd5
keep the file private and back it up, and publish only the public key, in trust.keys or in PROJECT_KEYS
$ sysora models sign ./pack --key ./demo.key
signed ./pack/manifest.toml with key 02eb3e3368880fd5
```

That key is not the project key, so a build that trusts only the project key refuses the pack, and `trust.keys` accepts it. The `1` in the first message is the project key that the binary carries:

```console
$ sysora models verify --config plain.toml
ok       nano-memory
ok       nano-cpu
ok       nano-io
signature rejected: the signature does not match any of the 1 trusted keys
$ sysora models verify --config trusting.toml
ok       nano-memory
ok       nano-cpu
ok       nano-io
signature ok       key 02eb3e3368880fd5
```

`plain.toml` only sets `models.dir`. `trusting.toml` also has `trust.keys = ["ed25519:a2558389385628fdb961767ce243f2dff3688ebd04dd4a02dfcd7bc0b201da69"]`. On the pack of the repository, with no `[trust]` table at all, `models verify` ends with `signature ok       key 9d99c37a9d7e5069`, and `models install` of the same pack with `trust.require_signed_models` set prints `The manifest is signed by key 9d99c37a9d7e5069`.

The errors name the cause and exit 1, and a missing `--out` or `--key` is a usage error with exit 2:

```console
$ sysora models keygen --out ./demo.key
error: ./demo.key already exists, so no key was written
$ sysora models sign ./pack --key ./demo.key
error: ./demo.key can be read by other users (mode 644), run chmod 600 on it
$ sysora models sign ./nowhere --key ./demo.key
error: ./nowhere has no manifest.toml, so it is not a model pack
```

**What they do not do.** They do not publish a key, rotate one or keep one for you, and they contact no network. They sign a manifest and nothing else. How the project signs `sysora-trained`, and what to do when its key is rotated or lost, is in [Releasing](releasing.md#signing-the-model-pack). The output above is from a debug build of this branch.

## `redact`

```console
$ sysora redact [--ips] [--emails] [--no-entropy] [--entropy-threshold <BITS>] [--entropy-min-length <CHARS>]
                [--secret-key <NAME>]... [--check] [--quiet] [--format text|json]
                [--fingerprint [--top <COUNT>]] [--sample-budget <LINES> [--sample-window <DURATION>]]
```

Reads standard input line by line, masks the secrets the way the agent masks its records, and writes the result to standard output. The report goes to standard error, so a pipe carries only text: `journalctl -u app | sysora redact | less`. The engine, what it detects and how it was measured are in the [`sysora-redact` README](../crates/redact/README.md), and the settings it starts from are the `[privacy]` table of the [configuration](configuration.md#privacy).

A line that has nothing to mask is written as it was read, with its line ending. A line of more than 1 MiB is cut there and ends with `[TRUNCATED:<n> bytes]`. Bytes that are not UTF-8 are replaced with U+FFFD. A private key block is masked across its lines, and a block that never ends stays masked for 16 KiB. The command holds one line in memory at a time, plus the template table of `--fingerprint`, which is limited to 1024 templates.

```console
$ printf 'start\nAuthorization: Bearer abcdEFGH12345678xyz\nend\n' | sysora redact
start
Authorization: [REDACTED:bearer]
end
sysora redact: 3 lines, 1 changed, masked bearer 1
```

| Option | Meaning |
| --- | --- |
| `--ips` | Also mask IPv4 and IPv6 addresses, except loopback and unspecified ones. |
| `--emails` | Also mask e-mail addresses. |
| `--no-entropy` | Do not mask long random looking strings. |
| `--entropy-threshold <BITS>` | Entropy a string must reach, 2.0 to 6.0. |
| `--entropy-min-length <CHARS>` | Shortest string the entropy rule looks at, 16 to 256. |
| `--secret-key <NAME>` | Also treat the values of this field name as secret. Repeatable. |
| `--check` | Write no text. Exit 1 when something would be masked, 0 when nothing would, so a script or a pre-commit hook can stop on it. |
| `--quiet` | Do not print the report. |
| `--fingerprint` | Print the most frequent line templates instead of the text: a count, a 16 digit hash and the template, where numbers, addresses, timestamps, UUIDs and hexadecimal runs are placeholders. `--top <COUNT>` sets how many, 10 by default. The hash is stable across runs and hosts, see [the crate README](../crates/redact/README.md#log-fingerprints). |
| `--sample-budget <LINES>` | Keep at most this many lines per window and drop the rest. The drops are counted in the report. `--sample-window <DURATION>` sets the window, 10 seconds by default. Lines are redacted before they are sampled, so a dropped line cannot break the masking of a private key block. |
| `--format text\|json` | The format of the report, and of the templates with `--fingerprint`. The JSON report is one object: `lines`, `lines_changed`, `lines_dropped`, `masked` by kind and `truncated_bytes`. |

The report never holds the masked text. Settings that are out of range, such as an entropy threshold of 1.0, fail before any input is read and exit with 1. An option that needs another, such as `--top` without `--fingerprint`, is a usage error and exits with 2. Redaction lowers the chance that a secret leaves a host and does not prove that none does, see the known gaps in the crate README.

## `replay` and `trace`

```console
$ sysora replay TRACE [--format text|json]
$ sysora trace TRACE [--format text|json]
```

`replay` runs the configured observers over a trace written by the [recorder](recording.md) and prints the findings and incident events they produce. With `--format json` the records go to stdout as the JSON lines a sink writes, and the summary of rounds, findings, incident events and series interruptions goes to stderr, so the output can be piped and compared. The replay uses the interval, the resource and the boot identifier stored in the trace. It runs no collector and reads no metric file. It still detects the environment from a few local files and environment variables, which does not change its output, and it loads the model pack from `models.dir` when models are enabled. It does not write the configured sinks, the status file or a trace. Use `--config` to replay the same trace under other rules or another model pack.

`trace` prints the header of a trace and counts its rounds, series, values and interruptions. With `--format json` it prints the same as one JSON object.

Both exit 1 with `error: <message>`. The message names the file only when it cannot be read, as in `cannot read <path>: <cause>`. A damaged record, a second header and a reference to a series that the trace never declared are reported with their line number, as in `line 3 is not a valid trace line: <cause>`. An empty trace, a first line that is not a header and a schema that this build does not read are reported without the file name or a line. A last line cut short, which is what a crash leaves, is not an error: the rounds before it are used and the output says so.

## `predict`

```console
$ sysora predict [--trace <PATH>] [--records <PATH>]... [--series <PATTERN>]... [--mount <MOUNT>]...
                 [--horizon <DURATION>] [--lookback <DURATION>] [--limit <VALUE>]
                 [--method auto|robust|damped] [--format text|json]
```

`predict` answers one question about a recorded history: when will each series reach its limit, and how sure is that? It reads a trace written by the [recorder](recording.md), fits the recent history of each selected series with [the forecasting core](observers.md#the-forecasting-core) that the `forecast` observer of the agent uses, and prints the time to the limit with a range and a confidence label, or the reason it has no answer. A refusal is a named state. It is never a zero or a guess.

It starts no collector, needs no running agent and writes nothing. It reads the trace, the records files you name and, only to explain a missing series, the status file. Its notion of now is the time of the last round in the trace, not the clock, so the same trace always gives the same answer, and a trace that ended last week is read as of last week. [ADR 0054](adr/0054-sysora-predict-reads-a-recorded-trace-and-never-starts-a-collector.md) records why.

| Option | Default | Meaning |
| --- | --- | --- |
| `--trace <PATH>` | the recorder path of the configuration | A trace file, or a directory that holds `trace.jsonl`. The rotated files next to it, `trace.jsonl.1` and the like, are read too, oldest first. With no option and the recorder off in the configuration, it exits 1 and says so. |
| `--records <PATH>` | none | A records file of a file sink. It can be given more than once. It adds what the `forecast` rules of the agent said about each series, see [what the agent said](#what-the-agent-said). |
| `--series <PATTERN>` | the series that can run out, see below | A metric name. `*` matches any run of characters, so `fs.*` is every metric that starts with `fs.`. It can be given more than once, up to 32 patterns of up to 128 bytes, with letters, digits, `_`, `.` and `*`. |
| `--mount <MOUNT>` | every mount | Keep only the file system series of this mount. It can be given more than once, up to 32. A series that has no mount label, such as `mem.available_bytes`, is kept. |
| `--horizon <DURATION>` | `24h` | How far past the end of the history to look, from `1m` to `30d`. |
| `--lookback <DURATION>` | four times the horizon, between `1h` and `7d` | How much history to fit, from `10m` to `7d`. |
| `--limit <VALUE>` | the built-in limit of each metric | The limit to forecast against, for one metric. A number in the unit of the metric, or with a unit that fits it: `0`, `5GiB`, `500 MB` or `90%`. Bytes take `B`, `KB`, `MB`, `GB`, `TB` and `KiB`, `MiB`, `GiB`, `TiB`, and a percentage takes `%`. It is an error to give it when the selection holds more than one metric. |
| `--method <METHOD>` | `auto` | The trend model: `auto`, `robust` or `damped`. `auto` fits the robust trend, removes a daily pattern when the history has two full days to learn it from and the pattern takes out enough noise, and switches to the damped trend only when the series is clearly slowing down. |
| `--format <FORMAT>` | `text` | `text` or `json`. |
| `--json` | off | The same as `--format json`. It conflicts with `--format`. |

A value out of range is a usage error with exit 2, as in `invalid value '10s' for '--horizon <DURATION>': 10s is not in 1m..=30d`.

Without `--series` it takes the five series that can run out: `fs.avail_bytes`, `fs.inodes_used_percent`, `mem.available_bytes`, `swap.used_percent` and `cgroup.memory_used_percent`. Any other metric can be named. A metric that has no built-in limit needs `--limit`, and without it the state is `limit_unknown`. The built-in limits are:

| Metric | Limit | Heading |
| --- | --- | --- |
| `fs.avail_bytes`, `mem.available_bytes` | 0 | falling |
| `fs.used_percent`, `fs.inodes_used_percent`, `mem.used_percent`, `swap.used_percent`, `cgroup.memory_used_percent`, `cgroup.pids_used_percent`, `kernel.tasks_percent`, `kernel.conntrack_percent`, `kernel.file_handles_percent` | 100 | rising |

### How it reads the history

It rebuilds each series in the same kind of bounded store the agent keeps, raw samples plus the one minute and ten minute [retention tiers](configuration.md#storetiers), with a raw ring of 4,320 samples where the default of the agent is 360. A series that is shorter than the raw ring is read in raw samples whatever the lookback is. When the raw ring has dropped samples and the lookback is longer than what it still holds, the finest tier that covers the lookback is read instead, which is how a seven day lookback stays cheap, as [ADR 0053](adr/0053-forecasts-read-the-retention-tiers-after-the-raw-ring-drops-a-point.md) decides. The `BASIS` column of the report says which one was used.

The reading is bounded. It reads at most 1 GiB of trace files, 256 series, 4,320 raw samples per series, and remembers at most 64 mounts. A trace over the byte limit is an error, and series past the limit are counted in a note and left out.

### Reading the report

The values here are from a synthetic trace of 12 hours at one round a minute, where available memory falls steadily, the file system fills slowly, inode use is flat, swap is unused and no cgroup memory series was recorded. The records file is the output of `sysora replay` over the same trace.

```console
$ sysora predict --trace trace.jsonl --records records.jsonl
```

```text
history   1 file, 720 rounds, 2026-12-20 06:00:00Z to 2026-12-20 17:59:00Z, sampled every 1m
forecast  up to 1d ahead of the end of the history, fitting the last 4d, method auto

SERIES                                                                  STATE                          NOW        LIMIT   TIME TO LIMIT  RANGE                        CONFIDENCE                                     BASIS
fs.avail_bytes{device="/dev/vdb1",fstype="ext4",mount="/data"}          not_exhausting_within_horizon  60.8 GiB   0 B     1d 14h 1m 35s  1d 14h 30s to 1d 14h 2m 38s  medium, far beyond the window that was fitted  theil_sen over 11h 59m (720 points, raw samples)
fs.inodes_used_percent{device="/dev/vdb1",fstype="ext4",mount="/data"}  no_trend                       12.0%      100.0%  -              -                            -                                              theil_sen over 11h 59m (720 points, raw samples)
mem.available_bytes                                                     forecast                       461.4 MiB  0 B     42m 54s        42m 16s to 43m 32s           high                                           theil_sen over 11h 59m (720 points, raw samples)
swap.used_percent                                                       no_trend                       0.0%       100.0%  -              -                            -                                              theil_sen over 11h 59m (720 points, raw samples)
cgroup.memory_used_percent                                              series_missing                 -          -       -              -                            -                                              -

why
  fs.avail_bytes{device="/dev/vdb1",fstype="ext4",mount="/data"}: reaches the limit in about 1d 14h 1m 35s, range 1d 14h 30s to 1d 14h 2m 38s, which is after the horizon
  fs.inodes_used_percent{device="/dev/vdb1",fstype="ext4",mount="/data"}: the slope is between -0.00013% per hour and 0.00052% per hour, a range that includes zero, so there is no trend to extrapolate
  swap.used_percent: the series is constant over the window
  cgroup.memory_used_percent: the trace holds no samples named cgroup.memory_used_percent and there is no status file to say why

what the agent said, from the records
  mem.available_bytes: memory.exhaustion_forecast raised warning at 2026-12-20 17:47:00Z: Available memory will run out: mem.available_bytes will reach 0 in about 54m

1 of 5 series forecast to reach their limit within the horizon
```

The machine that ran this has no status file, so the command also printed a note on stderr:

```text
note: the status file cannot explain the missing series: cannot read /run/sysora/status.json: No such file or directory (os error 2)
```

- **history.** The files read, the rounds in them, the first and the last time, and the interval between rounds. It adds `the last line was cut short and ignored` when a crash left a partial last line.
- **forecast.** The horizon, how much history was fitted, and the method.
- **SERIES.** The metric with its labels, as in the trace, sorted by name. A pattern that matched nothing is listed as typed.
- **STATE.** What the core could say, see [the states](#the-states). `forecast (possible)` marks a series whose median time is after the horizon but whose earliest end of the range is inside it.
- **NOW.** The value of the fitted trend at the end of the history. It is close to the last sample but is not the last sample.
- **LIMIT.** The limit that was used.
- **TIME TO LIMIT.** The median time until the series reaches the limit, counted from the end of the history.
- **RANGE.** The range of that time. It is meant to hold the truth about 80% of the time and is not a calibrated probability: on a clean straight line it is wider than needed, and on series with steps, cycles or growth it can be wrong, see [the backtest](evaluation.md#forecast-backtest). `or later` means the slow end of the range does not reach the limit.
- **CONFIDENCE.** `high`, `medium` or `low`, with the reasons when the label was lowered: `accelerating`, the series is speeding up so a straight line is optimistic; `level off the line`, the newest values sit away from the fitted line; `far beyond the window that was fitted`, the time to the limit is more than three times the history that was fitted. `wide range` explains a `low` with no other reason. The label orders the quality of the estimate. It is not a probability.
- **BASIS.** The model, `theil_sen` for the robust trend or `damped_trend`, the span of history fitted, the points in it, and where they came from: `raw samples`, `1m tier` or `10m tier`.
- **why.** One line for each series that needs it: a trend that is not exhausting, a range that includes zero, the reason a series has no answer, or the daily pattern that was removed.
- **what the agent said, from the records.** Only with `--records`, see below.
- **Last line.** The number of series whose median time is inside the horizon, which is what the exit code reports.

A shorter horizon changes the answer, because the question changes. The same memory series, asked about the next 30 minutes:

```console
$ sysora predict --trace trace.jsonl --series 'mem.*' --horizon 30m
```

```text
history   1 file, 720 rounds, 2026-12-20 06:00:00Z to 2026-12-20 17:59:00Z, sampled every 1m
forecast  up to 30m ahead of the end of the history, fitting the last 2h, method auto

SERIES               STATE                          NOW        LIMIT  TIME TO LIMIT  RANGE              CONFIDENCE  BASIS
mem.available_bytes  not_exhausting_within_horizon  461.4 MiB  0 B    42m 54s        42m 42s to 43m 6s  high        theil_sen over 2h (121 points, raw samples)

why
  mem.available_bytes: reaches the limit in about 42m 54s, range 42m 42s to 43m 6s, which is after the horizon

0 of 1 series forecast to reach their limit within the horizon
```

`--limit` replaces the built-in limit of one metric. Here the question is when the file system would have less than 10 GiB free, with the robust model and two days of horizon:

```console
$ sysora predict --trace trace.jsonl --series fs.avail_bytes --mount /data --limit 10GiB --horizon 2d --method robust
```

```text
history   1 file, 720 rounds, 2026-12-20 06:00:00Z to 2026-12-20 17:59:00Z, sampled every 1m
forecast  up to 2d ahead of the end of the history, fitting the last 7d, method robust

SERIES                                                          STATE     NOW       LIMIT     TIME TO LIMIT  RANGE                           CONFIDENCE  BASIS
fs.avail_bytes{device="/dev/vdb1",fstype="ext4",mount="/data"}  forecast  60.8 GiB  10.0 GiB  1d 7h 46m 31s  1d 7h 45m 30s to 1d 7h 47m 29s  high        theil_sen over 11h 59m (720 points, raw samples)

1 of 1 series forecast to reach their limit within the horizon
```

### The states

| State | Meaning |
| --- | --- |
| `forecast` | The series is heading for its limit and the median time is inside the horizon. This is the state that makes the exit code 3. |
| `not_exhausting_within_horizon` | The series does not reach its limit inside the horizon. The `why` line says whether it is moving away from the limit, levelling off short of it at an asymptote, or reaches it only after the horizon, and when. |
| `no_trend` | The series is constant over the window, or the range of its slope includes zero, so nothing is extrapolated. A slope that cannot be told from zero is not a trend, and the value at the end of the horizon is the level, not a line. |
| `limit_reached` | The series is already past its limit, and says by how much. |
| `limit_unknown` | The metric has no built-in limit and `--limit` was not given. The slope is shown, with its range. |
| `insufficient_history` | The history after the last interruption holds fewer than 30 points or less than 30 minutes. The line says how many points and how much time were found and needed. |
| `series_reset` | A counter reset or a clock step interrupted the series, and what follows it is too short. Only the history after the interruption is ever used. |
| `gap_too_large` | A gap of more than six times the usual step splits the history and what follows it is too short, or the newest sample is older than that before the end of the history, so the series stopped and a line through it would be a guess. |
| `not_finite` | A value in the history is not a finite number. |
| `series_missing` | No series in the trace matches the pattern. The `missing.cause` says why, see below. |

A forecast that crosses the limit does not stop there: `at_horizon` in the JSON is the straight projection to the end of the horizon, past the limit if the series crosses it.

### Why a series is missing

A pattern that matches no series is listed with the state `series_missing`, and `predict` reads the status file of the agent, the one in the configuration, to say why. The cause is one of:

| Cause | Meaning |
| --- | --- |
| `collector_unsupported`, `collector_denied`, `collector_disabled`, `collector_stuck` | The status file reports that the collector, or the signal, that produces the metric is in that state, with its reason and since when. |
| `not_recorded` | The collector is degraded or available, but this trace has no samples named so: the recording may predate it, or this host does not produce it. |
| `not_in_trace` | The trace holds no samples with that name and the status file does not explain it, or there is no status file. |
| `no_series_on_mounts` | The trace has the metric, but only for mounts that `--mount` left out. The line lists the mounts it has. |

When the status file cannot be read, a note on stderr says so, and the cause is `not_in_trace`. The status file describes the host where `predict` runs. For a trace that was recorded on another host, a cause that comes from it may not apply to the host of the trace.

### What the agent said

`--records` points at a records file of a file sink. For each series, `predict` then shows the latest finding of each rule of the `forecast` observer: the rule, its phase, its severity, when it happened and its summary. The agent raises a finding only inside the warning and critical times of its rule, and the shipped memory rule warns at one hour, so a forecast that looks further ahead can be earlier than the agent. It reads at most 4,096 findings and says so when there are more. A records file that does not exist, or one that holds no finding of the `forecast` observer, is a note on stderr.

### The JSON report

`--format json` prints one object: `history` (`files`, `rounds`, `from` and `to` in Unix milliseconds, `interval_seconds`, `truncated`), `horizon_seconds`, `lookback_seconds`, `method`, `series`, `exhausting_within_horizon` and `notes`. Each entry of `series` has `series`, `metric`, `labels`, `unit`, `state`, `detail`, `limit` (`value`, `source` as `built_in` or `option`, `heading`), `as_of`, `prediction`, `unfitted`, `missing` and, for a series that has findings in a `--records` file, `agent`.

`prediction` is null when there is no fit. When there is one it holds `model`, `window` (`from`, `to`, `span_seconds`, `points`, `fitted_points`, `source` as `raw` or `tier`, `resolution_seconds`, `bounded_by`, `gap`), `samples`, `effective_samples`, `level`, `slope` (`per_second`, `low`, `high`), `residual_scale`, `limit`, `at_horizon` (`median`, `low`, `high`), `verdict`, `curvature`, `seasonality` and `assurance` (`confidence`, `relative_width`, `effective_samples`, `downgrades`). The `verdict` has the same `state` as the report, and for a forecast `time` (`median_seconds`, `earliest_seconds`, `latest_seconds`, which is null when the range is open) and `reach` as `within` or `possible`. For a series with no fit, `unfitted` holds the state and the counts that were found and needed, and for a missing series `missing` holds the `cause`, the `collector`, the `capability`, the `reason` and `since`.

A series that is constant, and one that is missing, as the command prints them:

```json
{"series":"swap.used_percent","metric":"swap.used_percent","labels":{},"unit":"percent","state":"no_trend","detail":"the series is constant over the window","limit":{"value":100.0,"source":"built_in","heading":"rising"},"as_of":1797789540000,"prediction":{"model":"theil_sen","window":{"from":1797746400000,"to":1797789540000,"span_seconds":43140.0,"points":720,"fitted_points":128,"source":"raw","resolution_seconds":0,"bounded_by":null,"gap":null},"samples":720,"effective_samples":128.0,"level":0.0,"slope":{"per_second":0.0,"low":0.0,"high":0.0},"residual_scale":0.0,"limit":100.0,"at_horizon":{"median":0.0,"low":0.0,"high":0.0},"verdict":{"state":"no_trend","reason":"constant"},"curvature":"none","seasonality":{"state":"fewer_than_two_periods","span_seconds":43140.0},"assurance":null},"unfitted":null,"missing":null}
{"series":"cgroup.memory_used_percent","metric":"cgroup.memory_used_percent","labels":{},"unit":null,"state":"series_missing","detail":"the trace holds no samples named cgroup.memory_used_percent and there is no status file to say why","limit":null,"as_of":null,"prediction":null,"unfitted":null,"missing":{"cause":"not_in_trace","collector":"cgroup","capability":null,"reason":null,"since":null}}
```

### Exit codes and errors

`predict` exits 0 when it ran and no series has its median time inside the horizon, 3 when at least one has, and 1 when it could not run: no trace to read, a trace over the byte limit or one that cannot be read or is not a trace, a `--limit` that is given with more than one metric or whose unit does not fit the metric, or a pattern or mount that is not valid. Whatever the findings, a series with no answer does not change the code. It exits 2 for a usage error. It installs no signal handler, so Ctrl-C ends it as it ends any process.

```text
error: there is no trace at nothere.jsonl
error: --limit gives one number but the selection holds 4 metrics (fs.avail_bytes, fs.inodes_used_percent, mem.available_bytes, swap.used_percent), name one with --series
```

### What it does not do

- It does not read the live host. It forecasts a recorded history, so a trace that is short, interrupted or flat says so with a state and not with a number.
- It does not know the future. A forecast is a line through the recent past. A step, a clean-up or a growth that speeds up is not in the past, and the [backtest](evaluation.md#forecast-backtest) shows where that fails.
- It does not run a model of the pack. No trained model forecasts a series in this release, see [models.md](models.md#predictor), and `--method` only chooses among the statistical trend models.
- It does not change the rules of the agent. The shipped `forecast` rules keep their estimator and their window.
- It writes no file, opens no port and runs no command.

## `hub`

Needs a build with the `uplink` feature for `join` and with the `hub` feature for the rest, which is what `Dockerfile.hub` builds. In a default build every `hub` command exits 1 and names the missing feature. The `notify` and `otel` features of the CLI turn on the matching Hub features, see [the Hub](hub.md#notifications). The model is in [the Hub](hub.md).

| Command | What it does |
| --- | --- |
| `hub start [--hub-config PATH]` | Run the Hub until SIGINT or SIGTERM. It prints the listen address, the API socket and the CA pin. |
| `hub status` | Version, uptime, connected hosts, tenants and the CA pin of a running Hub. |
| `hub tenants` | The tenants the Hub holds. |
| `hub enroll --tenant T [--name N] [--role host\|operator]` | Print a one-time enrollment token for a host, or for an operator who will read the tenant. |
| `hub revoke --tenant T --host H` | Revoke every credential of a host or of an operator. |
| `hub operators --tenant T` | The operator credentials of a tenant: id, state, creation and expiry. Local socket only. |
| `hub hosts --tenant T` | The hosts of a tenant: last seen, connection, credential, open incidents, governor level and when the last status arrived. |
| `hub incidents --tenant T [--open] [--host H] [--limit N]` | The incidents of a tenant, newest first. |
| `hub case ID --tenant T --host H` | Print a case file. |
| `hub console --tenant T [--listen ADDR] [--hosts-per-page N] [--incidents-per-page N]` | Serve a read-only web view of one tenant on a loopback address or a Unix socket until SIGINT or SIGTERM, and print the address. Takes `--remote` and `--identity` like the commands that read, and then the tenant defaults to the one of the identity. The limits and what it shows are in the [Console guide](console.md). |
| `hub agent-status --tenant T --host H` | Print the last `sysora status` report the host sent, or the whole document with `--format json`. 404 when the host never sent one. |
| `hub notify status` | The counters and the last error of every notification channel. Local socket only. |
| `hub notify test CHANNEL [--dry-run]` | Send a test notification through one channel, or only render it. Exits 1 when it was not delivered. Local socket only. |
| `hub otel status` | The counters and the last error of the OpenTelemetry export. Local socket only. |
| `hub otel test [--dry-run]` | Send one test log record to the collector, or only render the request. Exits 1 when it was not delivered. Local socket only. |
| `hub join --token TOKEN [--address HOST:PORT] [--server-name NAME] [--name N] [--role host\|operator] [--identity PATH]` | Enroll this host and write the identity to `[hub] identity`, or with `--role operator` enroll an operator and write the identity to `--identity`, which needs no agent configuration. |

`--hub-config` (default `/etc/sysora/hub.toml`) names the Hub configuration the client commands read to find the API socket. `--socket PATH` overrides it. `--format text|json` is available on every command that prints data. `join` reads the agent configuration, the global `--config`, for `[hub] address`, `server_name` and `identity`, and creates the directory of the identity with mode `0700`; the identity file is written with mode `0600`. An answer other than 200 from the Hub exits 1 and prints its status and message, for example 404 for a host that does not exist in the tenant or for a Hub without a `[notify]` table. The API is local to the Hub host, see [the local API](hub.md#the-local-api).

The commands that only read take `--remote HOST:PORT` with `--identity PATH` (and `--server-name NAME` when the certificate name differs from the host in the address) to query the [operator listener](hub.md#operators-over-the-network) instead of the local socket, with the identity that `join --role operator` wrote. The commands that change or administer the Hub (`enroll`, `revoke`, `operators`, `notify` and `otel`) refuse `--remote` on the client, before any connection.

`run` starts the uplink when `[hub] enabled` is true: it adds the Hub sink and the `agent.hub.*` series to the agent and stops the uplink after the agent, which waits at most three seconds for the queue to reach the spool.

## `code`, `sandbox` and `mcp`

These three commands exist only in a binary built with the Cargo feature of the same name (`code`, `sandbox`, `mcp`; `mcp` includes the other two). None is on by default: the released binary does not contain them, `sysora --help` does not list them, and the base agent is unchanged. Build them with `cargo build --release -p sysora-cli --features mcp`. The sizes are in [sandbox.md](sandbox.md#binary-size). Nothing in these commands is read by the agent, and none of them changes `sysora.toml`.

### `code`

```
sysora code search PATTERN [--literal] [-i] [--path PREFIX] [--max-matches N] [--repo DIR] [--format text|json]
sysora code symbols [NAME] [--exact] [--path PREFIX] [--max-results N] [--repo DIR] [--format text|json]
sysora code outline FILE [--repo DIR] [--format text|json]
sysora code blame FILE [--rev REV] [--repo DIR] [--format text|json]
sysora code log [--path PATH] [--rev REV] [-n COUNT] [--repo DIR] [--format text|json]
sysora code discover [--repo DIR] [--format text|json]
```

- Everything is read-only and bounded. Git is read by the crate itself, without running `git`, and `--repo` is a repository or a plain directory (`.` by default). Paths are relative to it, and one that is absolute or contains `..` is an error.
- `search` exits with status 1 when nothing matches. `symbols` and `outline` use tree-sitter grammars for Rust, Python, JavaScript, TypeScript, Go, Java and C. `outline` says when the file has syntax errors.
- `discover` lists languages, manifests, test locations, entry points and candidate build and test commands, each with the evidence it came from. It runs nothing.
- Truncation is always printed: a result that hit a limit says so.

### `sandbox`

```
sysora sandbox check [--format text|json]
sysora sandbox run [--tier TIER] [--backend NAME] [--workspace DIR] [--read-only PATH]... [--env NAME=VALUE]... [--timeout SECONDS] [--memory MIB] [--format text|json] -- COMMAND [ARG]...
```

`check` tests every backend and prints what each enforces. `run` refuses a command when the strongest available backend is weaker than `--tier` (`namespace` by default) and never falls back. Exit status of `run` is 0 when the command exited with 0. The options, the limits and the result are described in [sandbox.md](sandbox.md).

The binary calls itself as the sandbox helper: `sysora stage1` and `sysora stage2` are internal and take a request from the sandbox, not from a person.

### `mcp`

```
sysora mcp servers [--tooling PATH] [--format text|json]
sysora mcp tools [SERVER] [--tooling PATH] [--format text|json]
sysora mcp approve SERVER NAME --fingerprint SHA256 [--resource] [--tooling PATH]
sysora mcp serve [--http] [--repo DIR] [--tooling PATH]
sysora mcp token
```

- The configuration is a separate strict file, `tooling.toml`, next to `sysora.toml` or given with `--tooling`. See [configuration.md](configuration.md#tooling-file). Pins are kept in `mcp-pins.json` and the audit log in `mcp-audit.jsonl` in the state directory.
- `servers` lists the allowlist and connects to nothing.
- `tools` connects to each server (a stdio server with `sandbox = "required"` is started inside the sandbox) and lists its tools with `not_approved`, `approved` or `changed` and the SHA-256 fingerprint of each description. Exit status 1 when a server could not be listed.
- `approve` records that you reviewed that exact description. It refuses a fingerprint that differs from the one last observed. A tool whose description changes becomes `changed` and cannot be called until approved again.
- `serve` runs the read-only server on standard input and output, or with `--http` on the loopback address `serve.bind` with bearer tokens, rate limits and an audit entry per call. It offers `incidents.list`, `incidents.case_file` (from the records files of the configured sinks), `code.search` and `code.log`. It has no tool that changes anything.
- `token` prints a new bearer token once, with the SHA-256 to put in `tooling.toml`. Only the hash is stored.

**Not built:** the `probes.list` and `probes.run` tools are in the library and not wired in this command, and the client does not speak TLS, so an `https` server entry is refused. Nothing calls a pinned tool from an agent yet: the registry adapter exists in `sysora-mcp` and no harness uses it.

## `fix`

`sysora fix` exists only in a binary built with `cargo build --features coder`, which includes `code`, `sandbox`, `harness` and `intelligence`. The default build, the release archives and the host agent do not have it, and `sysora --help` there does not list it. It runs the [Coder](agent-runtime.md#sysora-coder): it works in a private copy of a repository, asks a model for a patch through typed tools, and calls the result verified only when the tests of the repository say so. It never changes the repository it reads.

```console
$ sysora fix CASE --repo PATH [--rev REV] [--workspace-root DIR] [--output DIR] [--keep-workspace]
    [--test-id ID] [--repetitions N] [--seed N] [--measure-seconds S] [--test-timeout S] [--test-memory MIB]
    [--read-only PATH]... [--env NAME=VALUE]... [--program-alias NAME=PROGRAM]... [--tier TIER]
    [--max-steps N] [--max-tool-calls N] [--max-tokens N] [--wall-seconds S] [--max-test-runs N]
    [--write-prefix PATH]... [--allow-protected] [--allow-mode-changes]
    [--policy FILE] [--allow-user-owned-policy] [--audit-dir DIR] [--sessions-dir DIR]
    [--dry-run] [--json]
$ sysora fix eval --output DIR [--provider NAME] [--json] [the test, limit and infrastructure options]
```

### Before the first run

- A provider that declares `tool_calling = true` under `[providers.NAME.capabilities]` of `providers.toml`, bound to the role `coder` with `sysora config agent set coder --provider NAME`. `config provider add` has no option for the capability, so the operator edits the file, and a provider that does not declare it is refused before anything is sent. The data goes where the class of the provider says. File contents and test output are labelled `restricted`, so the gate of `sysora-provider` admits them for a `local` or `private` provider, whose ceiling is `restricted`, and an `external` provider, whose ceiling is `aggregate` and cannot be raised, would be refused with `egress_refused`. This follows from the two crates and has not been run against an external provider.
- An audit chain, made with `sysora audit init --dir DIR` or found in the default place. The command does not create one, and says how.
- A sandbox. The tests of the repository run in the tier that `--tier` names at least (`namespace` by default). Where the host offers less, nothing is attempted and the exit status is 5.

### Arguments

- `CASE` is a case file (JSON, schema 1), any JSON document about the incident, `-` for standard input, or a plain description. An argument that is a file is read. An argument with a `/` or a `.json` ending and no spaces that is not a file is an error and not a description. The text is untrusted: it is cleaned, cut at a limit and shown to the model inside a data block.
- `--repo PATH` is the repository, a Git repository or a plain directory. A Git repository is copied from its committed tree, `HEAD` unless `--rev` names a commit, tag or branch, so uncommitted changes are not part of the copy, and a plain directory is copied as it is. The repository is opened read-only, and it must not hold or lie inside `--workspace-root` or `--output`. The defaults are `coder/workspaces` and `coder/artifacts` under the state directory of the agent. `--keep-workspace` keeps the copies and prints where they are.
- The tests. `--test-id` picks a discovered command (the dry run lists the ids), and the first one is used without it. `--repetitions` (3), `--seed` (1), `--measure-seconds` (600), `--test-timeout` (300 seconds per run) and `--test-memory` (2048 MiB per run) set the measurement and the limits. The sandbox starts with an empty environment and nothing of the host mounted: a toolchain needs `--read-only PREFIX` for the directory that holds it and `--env PATH=...`, Cargo needs `CARGO_HOME` and `RUSTUP_HOME` the same way, and a test command that names `python` can run `python3` with `--program-alias python=python3`.
- The limits of the session. `--max-steps` (24), `--max-tool-calls` (60), `--max-tokens` (200000), `--wall-seconds` (1200) and `--max-test-runs` (12), each up to a fixed ceiling.
- The permissions. `--write-prefix` limits where the model may change files and repeats (any path by default). `--allow-protected` lets it change CI, build and dependency files and `--allow-mode-changes` lets it change file modes, and both are off by default.
- `--policy FILE` uses an operator policy that defines the role `coder`, loaded with the same trust checks as `sysora policy`. Without it, a built-in policy allows the nine tools of the role and nothing else. `--audit-dir` and `--sessions-dir` move the audit chain and the session logs.

### What it prints and writes

The human report says whether the result is verified, the change with its files, the proof (the tests that were fixed or the new tests that reproduce the defect), the checks that did not pass, where the model stopped and why, and the artifacts. `--json` prints the report of [schema 1](agent-runtime.md#report-artifacts-and-exit-status) instead. The patch, the JSON report and a short text summary are written to `--output`, named by the SHA-256 of their content, with the report and the summary redacted. The patch is a unified diff, and `git apply --check` accepted the reference patches of the generated repositories, which come from the same generator.

`--dry-run` reads the case, copies the repository, locates files and discovers the tests, prints what would be sent to the model and which command would run, and stops. It needs no provider, runs no test, calls no model and leaves only a private copy that it removes.

Exit status: 0 verified, 4 a patch that is not verified, 5 no patch or tests that cannot be run, 1 an error, 2 a usage error, 130 interrupted. A model that fails during the session ends the job as `no_patch` with the reason, for example `model_unreachable`, and exits 5.

### `fix eval`

`sysora fix eval --output DIR` writes six small repositories into `DIR/tasks` (a Rust crate, a Python package and a JavaScript package, each with a defect introduced in the last commit and one introduced earlier, with visible tests that pass and hidden tests that expose it), runs the two baselines that need no model (no patch, and the revert of the last commit) and the reference solution in the sandbox, scores them by the hidden tests and prints the scorecard. `DIR` must not exist or be empty. The result is also written to `DIR/result.json`. A task whose tests cannot run in this host's sandbox, such as the Rust tasks when Cargo is not visible inside it, is listed as not scored and counts for no arm.

With `--provider NAME` the model arm also runs: the incident and the code of each generated repository are sent to that provider through the same gateway and loop as `fix`, and the patch is graded by the hidden tests, which the model never sees. The provider is used as it is configured, with its data class and its ceiling. Without it no model is contacted. The exit status is 0 when at least one task could be scored. What was run and what was not is in [evaluation.md](evaluation.md#evaluating-the-coder-e13-and-e14).

### What it does not do

It does not push, open a pull request, apply the patch to the repository or modify it in any way, and it does not run a model that is not configured. It does not read an incident by its id from the agent, and does not run on the Hub. **Verify:** no run used a real model. The tests drive the whole command through a scripted server on the loopback interface, which proves the wiring and not the quality of any model.

## `audit`, `policy`, `action` and `session`

These four commands exist only in a binary built with `cargo build --features harness`. The default build, and the release archives and packages, do not have them, and `sysora --help` does not list them. They are the operator side of the tools, policy, executor and session code described in [the agent runtime](agent-runtime.md) and [the security model](security.md). No command here calls a language model: there is no provider in this build.

All four use the state directory of the agent for their default locations: `audit/`, `sessions/` and `executor/` under it. The policy file is `/etc/sysora/policy.toml`.

```console
$ sysora audit init [--dir DIR]
$ sysora audit verify --key-file FILE [--dir DIR] [--json]
$ sysora audit show [--dir DIR] [--last N] [--kind KIND] [--session ID] [--json]
```

`audit init` creates a chain, which refuses a directory that already exists, and prints the root key once. Copy it somewhere the host cannot write, because the host keeps only an evolving key that cannot check the past. `audit verify` re-derives every key from the root key held in `FILE` and checks each entry, the links and the segments, and exits 1 with the report when the chain does not verify. `audit show` prints the newest `--last` entries (20 by default) and does not need the key, so it cannot tell that a chain was altered. A chain that lost its newest entries still verifies, because nothing outside the host records how long it should be.

```console
$ sysora policy check FILE
$ sysora policy simulate FILE CALLS [--role ROLE]
$ sysora policy show [--allow-user-owned]
```

`policy check` parses a file strictly and prints what it allows in plain words, with the first problem if it is invalid, and it does not apply the ownership checks. `policy simulate` reads a JSON file that lists calls and prints the decision for each, with the rule that decided, and runs nothing. `policy show` loads `/etc/sysora/policy.toml` with every trust check, so it fails when root does not own the file or when another user can write it. `--allow-user-owned` accepts a file that the current user owns, for an installation without root, and the output says that this gives up the separation from the agent.

```console
$ sysora action list
$ sysora action dry-run ACTION --params JSON [--role ROLE] [--dir DIR] [--allow-user-owned]
$ sysora action apply ACTION --params JSON [--approve HASH] [--role ROLE] [--dir DIR] [--allow-user-owned]
$ sysora action rollback RECORD [--role ROLE] [--dir DIR] [--allow-user-owned]
```

`action list` prints the four actions of the catalog: `cgroup.memory_high`, `cgroup.cpu_max`, `cgroup.io_max` and `process.terminate`. `dry-run` prints what the action would change, the hash of the action and what the policy says, and changes nothing. `apply` runs the action only if the policy allows it. When the policy asks for approval, `apply` stops and prints the hash, and running it again with `--approve HASH` is the approval, valid for the lifetime and the single use that the nonce ledger enforces. The executor keeps its own audit chain, which must exist first: run `sysora audit init --dir <executor-dir>/audit`. Every applied action leaves a record that `rollback` restores. Parameters are a JSON object, never a command line, and a path or a process is checked by the executor, not trusted from the text.

```console
$ sysora session list [--dir DIR]
$ sysora session show ID [--dir DIR]
$ sysora session resume ID [--approve APPROVAL]... [--deny APPROVAL]... [--role ROLE] [--allow-user-owned] [--audit-dir DIR]
$ sysora session cancel ID [--dir DIR]
```

`session list` and `show` read the session logs. `cancel` writes a marker that a running session notices within one poll interval, from any process. `resume` applies the approvals and denials it is given, runs the calls that were approved and reports where the session stands. It cannot continue the investigation, because no model is connected.

**Verify.** Nine integration tests run the built binary against temporary directories: creating and verifying a chain, a verification that fails after a byte is changed, checking and simulating a policy, a dry run and an apply on a fake cgroup tree with the audit and record files they leave, and the session commands. They ran and passed with `--features harness`. Nothing was run as root, against a real cgroup file system or against a real policy file under `/etc`.

## `reason`

This command exists only in a binary built with `cargo build --features reasoner`, which includes `harness` and `intelligence`. The released binary does not have it, `sysora --help` does not list it, and the host agent does not link the code (a test checks the dependency closure). It reads one case file and asks a language model for a diagnosis. Every claim in the answer is then checked in code, and what comes back is either a verified diagnosis or an escalation record. The design is in [Investigation](investigation.md#the-reasoner).

```console
$ sysora reason CASE [--format text|json] [--dry-run] [--policy PATH [--allow-user-owned-policy]]
                     [--max-steps N] [--max-tool-calls N] [--max-tokens N] [--wall-seconds N]
                     [--context-tokens N] [--max-probes N] [--max-probe-cost N]
                     [--allow-sensitive-probes] [--no-probes]
                     [--audit-dir DIR] [--sessions-dir DIR]
                     [--export-trajectory FILE --trajectory-source lab|real|synthetic [--trajectory-terms TERMS]]
$ sysora reason eval RUNS... [--key FILE] [--provider NAME] [--format text|json]
```

`CASE` is, in this order, an existing file, the path of one (anything with a `/` or ending in `.json` that is not a file is an error), or the id of an incident, in which case the newest readable `case-<id>-<n>.json` of `investigation.cases_dir` is used. A case file larger than 64 KiB or that does not parse is refused. With the `hub` feature, `--hub-tenant`, `--hub-host`, `--hub-config` and `--hub-socket` fetch the case file of an incident from the Hub instead.

The model is the provider that `sysora config agent set reasoner --provider NAME` bound to the role `reasoner` in the [providers file](configuration.md#the-reasoner-role). With no provider configured the command stops with `no provider is configured for the role `reasoner`, nothing was sent` and exit code 1. The case file is turned into a context of at most `--context-tokens` (6000), cleaned, redacted and fenced as data, before anything is sent. The provider's own data class and sensitivity ceiling still decide whether the egress gate lets it go.

- `--dry-run` builds the context and prints it with the limits, the tools and the probes the role may use, and what the redaction replaced. It contacts no provider, reads no providers file, writes no audit entry and no session, and runs no probe. It says whether the context fits.
- The limits default to 10 model steps, 24 tool calls, 60,000 tokens, 180 s of wall time, 12 probes with a total cost of 40 and the cost classes up to C2. The options lower or raise them within ceilings (steps 1 to 40, tool calls 1 to 100, tokens 1 to 1,000,000, wall time 1 to 1,800 s, context 1,500 to 200,000 tokens, at most 64 probes with a total cost of at most 1,000), and a value outside them is an error before anything runs. `--no-probes` removes the `probe.run` tool, so the model reasons over the case file alone; `--allow-sensitive-probes` lets it run the probes of the sensitive class.
- The tools go through the harness: the policy decides each call under the role `reasoner`, the checks that run falsifier probes use the role `verifier`, and every decision is in the audit chain, which must exist (`sysora audit init --dir DIR`; `--audit-dir` names it). Without `--policy` a built-in policy is used for the life of the process: both roles have the ceiling `read`, the autonomy `observe` and the sensitivity `identifying`, and its only rules allow `case.read` for the Reasoner and `probe.run` for the Reasoner and the checks. With `--policy` the file must define both roles, and it must be owned by root unless `--allow-user-owned-policy` is given. Sessions are stored in the session directory like any harness session.
- Probes run on the host where the command runs. A case file from another host can be read and reasoned about, but its probes would describe this host, not that one. Probing other hosts from the Hub is not built.

The text output starts with a line that says `verified diagnosis`, `escalated to a person` or `cancelled`. An escalation says why (`budget_wall_time`, `model_unreachable`, `answer_invalid`, `verification_failed`, `undetermined` and the others of the JSON field `escalation.reason`), what was tried, which checks failed, the tokens and time spent, and whether there is an unverified diagnosis, which is then labelled as not a verified diagnosis. `--format json` prints the same report with `status`, `verified`, `diagnosis`, `verification`, `escalation`, `probes`, `spent`, `model` (which includes the mode, `tools`, `json_constrained` or `json_prompted`, that discovery chose for the provider) and `context`.

| Exit code | Meaning |
| --- | --- |
| `0` | A verified diagnosis, or a dry run. |
| `1` | An error: no case, an unreadable file, no provider configured, an invalid limit or policy, no audit chain. Nothing was sent when the provider is missing. |
| `2` | A usage error. |
| `3` | An escalation: the session ended without a diagnosis that passed its checks. The report says why. |
| `130` | Cancelled with SIGINT or SIGTERM. The report says so and is not a diagnosis. |

`--export-trajectory FILE` appends one redacted trajectory record of the session to `FILE`, in the format that [`ml/`](lm-training.md) reads, with the file created private (mode 0600) and refused when the path is a link or not a regular file. `--trajectory-source` is required and says whether the case came from a Lab run, a real host or was made up. `--trajectory-terms` records the terms of the model that wrote the session (`open-weights-permissive`, `open-weights-restricted`, `hosted-forbids-training`, `operator-own` or `unknown`) and defaults to `unknown`, which keeps the record out of any training set. Escalated and cancelled sessions are exported too. The verdict that the record carries is the one of the checks (`accept` for a pass, `reject` for a fail, `inconclusive`), or `none` when no check ran, and a verdict is never invented.

### `reason eval`

`reason eval RUNS...` scores diagnoses against the faults that the [Lab](bench.md) injected, on recorded runs: each `RUNS` is a run directory (`trace.jsonl`, `timeline.toml`, `alerts.jsonl`) or a directory of them, at most 256 in all. For each run it replays the host at the moment of the first raised finding that its timeline attributes to a fault, builds the case file and scores two baselines that need no model: the case file of the shipping policy as it stands, and the same with an investigation that always runs the cheapest probe first. A baseline answers with the leading hypothesis of its case file when the investigation stopped confident, and otherwise it does not answer: the case counts as escalated, which is a case that the local layer would hand to the Reasoner. The model arm runs only with `--provider NAME`, which sends case file content derived from the recordings to that provider, so it is subject to that provider's data class and ceiling. Without it the output says `not run`. `--key FILE` replaces the answer key built into the binary. The method, the key and the numbers are in [Evaluating a detector](evaluation.md#e10-the-reasoner-against-injected-faults). A finding is attributed to a fault when it was raised inside the window of the fault with its tolerance, in a domain that the fault declares (any, when it declares none), and does not match a `[[condition]]` of the timeline, which names a state of the host that was there before the run. A run without a fault opens a case on its first finding outside the known conditions. A run with no such finding is skipped, and the reason is printed: for a fault, the agent did not detect it, and for a run without a fault, nothing would have been escalated. Times in a timeline are unix milliseconds. The command prints aggregates and run names, never paths or labels from the recordings, and exits 0 whenever it could score.

**Verify.** `crates/cli/tests/reason.rs` runs the built binary: a dry run that sends and writes nothing, the limits, the missing provider, a missing case file, an unreachable provider that ends with exit code 3, a provider that answers with a checked diagnosis (exit 0), one that answers nonsense (exit 3), the evaluation on small recordings, the model arm of the evaluation through the same kind of local provider, and the export of a trajectory. The provider in those tests is a local HTTP server that the test starts. Nothing was run against a real hosted provider or a real model.

## `completions`

```console
$ sysora completions SHELL
```

Prints the completion script of a shell on stdout. `SHELL` is `bash`, `elvish`, `fish`, `powershell` or `zsh`. The script is generated from the same command tree as `--help`, so it offers every command, subcommand and flag that the binary has, the values of the options that take a fixed set (`--format`, `--sink`, `--log-level`), the shells of `completions` itself, and file or directory names where an argument is a path. It does not read the configuration and writes nothing.

Put the output where the shell looks for completions, then open a new shell:

| Shell | Where the usual setups look |
| --- | --- |
| `bash` | `~/.local/share/bash-completion/completions/sysora`, or `source <(sysora completions bash)` in `~/.bashrc` |
| `zsh` | a file named `_sysora` in a directory of `$fpath`, before `compinit` runs |
| `fish` | `~/.config/fish/completions/sysora.fish` |

```console
$ mkdir -p ~/.local/share/bash-completion/completions
$ sysora completions bash > ~/.local/share/bash-completion/completions/sysora
```

An unknown or missing `SHELL` is a usage error and exits 2, with the list of shells on stderr for an unknown one. A closed pipe, as in `sysora completions bash | head`, exits 0.

**Verify.** The bash script was sourced in bash 5.2 and its function completed command names, subcommands (`agent s` gives `start` and `stop`) and the values of `--format` and `--sink`. The tests repeat that on every run when `bash` is installed. No other shell was run: zsh, fish, elvish and PowerShell were not available, so those four scripts are `clap_complete` output that nobody checked here, and the locations in the table are the usual ones, not checked either.

## `version`

```console
$ sysora version
sysora 0.1.0-alpha.4 (x86_64-linux)
```

Prints the version and the build target. `sysora --version` prints the version only. `version` does not read the configuration.
