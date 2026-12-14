# Command line

The `sysora` binary comes from the `sysora-cli` crate. It is a thin shell over the `sysora-agent` library: most commands load the configuration, call the library, and print the result. This page is the command reference. The configuration keys are in [configuration.md](configuration.md).

The version is `0.1.0-alpha.1`, a pre-release. Install it with `npm install -g sysora@next`, or download a static binary from the [release](https://github.com/cspatric/sysora/releases/tag/v0.1.0-alpha.1), or build one from source with `cargo build --release -p sysora-cli`, or run it with `cargo run -p sysora-cli -- <command>`. [Deployment](deployment.md) covers the other ways to install it.

This page describes the repository. The `init` command, the first-run menu, the user configuration file, exit code 130 and the `[info]` line that `doctor` prints when no configuration file exists are not in the `0.1.0-alpha.1` binaries. They need a build from source, or a pre-release newer than `0.1.0-alpha.1`.

## Conventions

```text
sysora [--config <PATH>] <COMMAND>
```

- `--config <PATH>` is global, so it can also follow the command. The `SYSORA_CONFIG` environment variable does the same. Without either, the first file that exists in this order is used: the user file, `$XDG_CONFIG_HOME/sysora/sysora.toml` or `~/.config/sysora/sysora.toml` (root never reads it), then `/etc/sysora/sysora.toml`. When none exists, the built-in defaults apply. An explicit path that cannot be read or parsed is an error. So is a file that the search finds and that is invalid: the search does not go on to the next file.
- The agent writes **records** (findings and incident changes) to stdout as JSON lines, and its own **logs** to stderr. The level and the format of the logs, `text` or `json`, come from `[logging]`. Only `run` produces logs.
- A command that fails prints `error: <message>` on stderr.
- A command whose output is cut by a closed pipe, such as `sysora snapshot | head`, exits 0.
- `sysora` with no command prints the help and exits 2. The exception is a first run on a terminal, where it opens [a menu](#the-welcome-menu) instead.

| Exit code | Meaning |
| --- | --- |
| `0` | Success. |
| `1` | Failure: a failed check, an unhealthy agent, an invalid configuration, an unreadable status file, a setup that could not write its file. |
| `2` | Usage error: an unknown flag, a bad value, or no command. |
| `130` | Interrupted: the setup of `init`, or the welcome menu, was cancelled with Esc or Ctrl-C or ended by SIGINT, SIGTERM or SIGHUP. Nothing was written. |

## Commands

| Command | What it does |
| --- | --- |
| [`init`](#init) | Create a configuration file with a guided setup. |
| [`run`](#run) | Run the agent until SIGINT or SIGTERM. |
| [`snapshot`](#snapshot) | Collect twice and print what the collectors see. |
| [`status`](#status) | Print the status file of a running agent. |
| [`health`](#health) | Probe for containers and Kubernetes. |
| [`doctor`](#doctor) | Check the configuration, the host and the model pack. |
| [`config check`](#config-check-and-config-show) | Validate the configuration. |
| [`config show`](#config-check-and-config-show) | Print the effective configuration as TOML. |
| [`models list`](#models-list-and-models-verify) | List the models of the installed pack. |
| [`models verify`](#models-list-and-models-verify) | Verify the SHA-256 digest of every model file. |
| [`replay`](#replay-and-trace) | Run the analysis again over a recorded trace. |
| [`trace`](#replay-and-trace) | Summarise a recorded trace. |
| [`version`](#version) | Print the version and the build target. |

## `init`

```console
$ sysora init [--output <PATH>] [--dry-run] [--force] [--no-animation]
$ sysora init --non-interactive [--output <PATH>] [--dry-run] [--force] [<answer options>]
```

Creates a configuration file with a guided setup. On a terminal it shows a banner, looks at the host while a spinner turns, asks a few questions with lists to choose from, shows the file it is about to write, and writes it only after a confirmation. With `--non-interactive` it asks nothing and builds the file from the defaults and the answer options, so a script can run it.

It asks only for settings that the agent reads today: the interval, the collectors, the container groups, the sinks, the status file, the recorder, the logs and the memory for models. Providers, credentials, a language model, remediation and operator authority are not offered, because nothing reads them yet. They are Conceptual and wait for [milestone I0](roadmap.md#i0-providers-credentials-and-sysora-init) and [ADR 0018](adr/0018-operator-authority-in-a-policy-file.md). [ADR 0019](adr/0019-interactive-setup-in-the-cli.md) records why the setup is a command of the binary and not an install script.

`init` does not load the current configuration, so it works when the file that exists is broken. To look at the host it runs every collector once, detects the environment, looks for the model pack and checks that the Docker socket exists, all with the built-in paths. It makes no network call and never opens the socket.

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
6. **Status file.** The recommended place for this user, another place, or no status file, which stops `sysora status` and `sysora health` from working.
7. **Recorder.** Whether to record every round to a [trace](recording.md), with an estimate of the disk it takes per day at the chosen interval, from about 2.2 kilobytes a round as measured on one real host, and the path of the trace. No is the default.
8. **Advanced settings.** Whether to change the log level, the log format and the memory for models in megabytes. No is the default.
9. **Where to save.** Only when `--output`, `--config` and `SYSORA_CONFIG` do not say, and never with `--dry-run`: the default place for this user, or a path typed in. A typed path may start with `~/`, must otherwise be absolute, and cannot be a directory. When the file exists, it asks `Replace it? A backup of the old file is kept.`, and asks for another path when the answer is no. `--force` skips the question.
10. **Review.** The file it would write is shown. The choices are to save it, to start over, or to cancel. With `--dry-run` the first choice is to finish without saving.

After it saves, it prints the path, the backup when there is one, and the next steps: `sysora doctor`, `sysora run` and `sysora status`. It warns when the file is somewhere that the commands do not search, because `--config` or `SYSORA_CONFIG` is then needed to use it. It also says when a system-wide file exists and the user file takes precedence over it.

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

## `run`

```console
$ sysora run --config /etc/sysora/sysora.toml
```

Runs the agent: collect, observe, publish, write the status file, and wait for the next round. It stops on SIGINT or SIGTERM. On the way out it flushes the sinks, writes a final status with `running` set to false, and exits 0. A configuration that is invalid, or a sink that cannot be opened, stops it before the first round with exit 1.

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

Reads the status file written by a running agent, at `status.path`, and prints it. With `--format json` it prints the whole report as JSON. It exits 1 when the file is missing or unreadable, with a message such as `error: cannot read /run/sysora/status.json: No such file or directory (os error 2)`, and when it is not a valid status file, with `error: <path> is not a valid status file: <cause>`.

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
- **sinks.** Each sink and whether its last delivery worked, `ok` or `failing`.
- **recorder.** Only when `recorder.enabled` is true: the rounds written, the bytes and the path of the trace, with `failing` and the number of errors when it cannot write. See [Recording and replay](recording.md).
- **store.** Series held, and samples refused because of the series limit, a non-finite value or an out-of-order timestamp.
- **collectors.** `healthy`, `degraded` (failing, and skipped for a growing number of rounds, up to 32) or `unavailable` (the data source is missing or cannot be read, and the collector has never worked), with the number of runs and failures, the samples of the last run, how long it took, and the last error.
- **capabilities.** Every source or signal that is not `available`, with its state (`degraded`, `unsupported`, `denied`, `disabled` or `stuck`), how long that has held and the reason code with its detail. It says `every source is available` when there is nothing to list. A collector that the configuration leaves out is `disabled`. The JSON report has the whole registry.
- **observers.** Rounds run and findings produced per observer, and whether it is `active` or `disabled` after repeated faults. `EVALUATED`, `INSUFFICIENT` and `UNAVAILABLE` count the series evaluations of each outcome: a series with too little history, or with data that is stale, is counted and its finding is held, not cleared. A model appears as `model:<id>`.
- **open incidents.** Each open incident with its domain, current and peak severity, how long it has been open, and how many of its findings are still active.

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
| `[info]` | A fact, not a problem. For example, a collector whose data source does not exist here, such as `cgroup` on a host without cgroup v2, shows its reason as `info`. So does a missing model pack: no pack has been published yet, and the agent runs on its statistical observers alone. So does the `configuration` line when no configuration file exists: the agent then runs on its built-in defaults, and the line points to [`sysora init`](#init). |
| `[warn]` | Something to look at: a degraded collector, a model that the loader rejected, a stale or unreadable status file, no sink configured. |
| `[FAIL]` | The agent cannot do its job: no collector has a data source (usually `/proc` is not mounted where `paths.proc` points), or the model pack is present but its manifest is invalid. |

When a configuration file was found, the first line is `[ ok ]` and names it, as in `valid (/home/me/.config/sysora/sysora.toml)`. A file that exists and is invalid fails the command before the report. The collectors run once, so rate metrics have no value yet and `disk` says so. The `environment` line is what detection found. [deployment.md](deployment.md#cloud-notes) explains it for AWS, GCP and Azure.

## `config check` and `config show`

```console
$ sysora config check
configuration is valid (/etc/sysora/sysora.toml)
$ sysora config show
```

`config check` validates the configuration and names where it came from: a file, or `built-in defaults`. It exits 1 with the reason when the configuration is invalid. `config show` prints the effective configuration, the file merged over the defaults, as TOML. Feed the output back to `config check` and it is valid. See [How the file is loaded](configuration.md#how-the-file-is-loaded).

## `models list` and `models verify`

```console
$ sysora models list
$ sysora models verify
```

Both read the pack in `models.dir`.

`models list` loads the pack inside `models.memory_budget_mb` and shows each model with its tier, domain, number of parameters, memory, and state, `loaded` or `rejected: <reason>`, then how much of the budget is in use. It exits 0 when the pack is missing, saying `no model pack at <dir>`, and when models are rejected. It exits 1 when the manifest itself cannot be read or is invalid.

`models verify` checks the SHA-256 digest of every model file against the manifest, and prints `ok <id>` or `rejected <id>: <reason>` for each. It exits 1 when any model is rejected, and when the pack is missing.

The values here are examples.

```text
sysora-nano 0.1.0 (/usr/share/sysora/models)
ID           TIER  DOMAIN  PARAMETERS  MEMORY   STATE
nano-memory  nano  memory  241         1.2 KiB  loaded
1.2 KiB of 100.0 MiB in use
```

No trained model exists yet, so the install ships an empty pack directory and both commands report that there is no pack. [observers.md](observers.md#the-model-pack) describes the format and the reasons a model is rejected.

## `replay` and `trace`

```console
$ sysora replay TRACE [--format text|json]
$ sysora trace TRACE [--format text|json]
```

`replay` runs the configured observers over a trace written by the [recorder](recording.md) and prints the findings and incident events they produce. With `--format json` the records go to stdout as the JSON lines a sink writes, and the summary of rounds, findings, incident events and series interruptions goes to stderr, so the output can be piped and compared. The replay uses the interval, the resource and the boot identifier stored in the trace. It runs no collector and reads no metric file. It still detects the environment from a few local files and environment variables, which does not change its output, and it loads the model pack from `models.dir` when models are enabled. It does not write the configured sinks, the status file or a trace. Use `--config` to replay the same trace under other rules or another model pack.

`trace` prints the header of a trace and counts its rounds, series, values and interruptions. With `--format json` it prints the same as one JSON object.

Both exit 1 with `error: <message>`. The message names the file only when it cannot be read, as in `cannot read <path>: <cause>`. A damaged record, a second header and a reference to a series that the trace never declared are reported with their line number, as in `line 3 is not a valid trace line: <cause>`. An empty trace, a first line that is not a header and a schema that this build does not read are reported without the file name or a line. A last line cut short, which is what a crash leaves, is not an error: the rounds before it are used and the output says so.

## `version`

```console
$ sysora version
sysora 0.1.0-alpha.1 (x86_64-linux)
```

Prints the version and the build target. `sysora --version` prints the version only. `version` does not read the configuration.
