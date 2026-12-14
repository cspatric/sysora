# Command line

The `sysora` binary comes from the `sysora-cli` crate. It is a thin shell over the `sysora-agent` library: every command loads the configuration, calls the library, and prints the result. This page is the command reference. The configuration keys are in [configuration.md](configuration.md).

The version is `0.1.0-alpha.1`, a pre-release. Install it with `npm install -g sysora@next`, or download a static binary from the [release](https://github.com/cspatric/sysora/releases/tag/v0.1.0-alpha.1), or build one from source with `cargo build --release -p sysora-cli`, or run it with `cargo run -p sysora-cli -- <command>`. [Deployment](deployment.md) covers the other ways to install it.

## Conventions

```text
sysora [--config <PATH>] <COMMAND>
```

- `--config <PATH>` is global, so it can also follow the command. The `SYSORA_CONFIG` environment variable does the same. Without either, `/etc/sysora/sysora.toml` is used when it exists, and the built-in defaults otherwise. An explicit path that cannot be read or parsed is an error.
- The agent writes **records** (findings and incident changes) to stdout as JSON lines, and its own **logs** to stderr. The level and the format of the logs, `text` or `json`, come from `[logging]`. Only `run` produces logs.
- A command that fails prints `error: <message>` on stderr.
- A command whose output is cut by a closed pipe, such as `sysora snapshot | head`, exits 0.
- `sysora` with no command prints the help and exits 2.

| Exit code | Meaning |
| --- | --- |
| `0` | Success. |
| `1` | Failure: a failed check, an unhealthy agent, an invalid configuration, an unreadable status file. |
| `2` | Usage error: an unknown flag, a bad value, or no command. |

## Commands

| Command | What it does |
| --- | --- |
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
[ ok ] configuration         valid (built-in defaults)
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

15 passed, 3 informational, 0 warnings, 0 failures
```

| Tag | Meaning |
| --- | --- |
| `[ ok ]` | The check passed. |
| `[info]` | A fact, not a problem. For example, a collector whose data source does not exist here, such as `cgroup` on a host without cgroup v2, shows its reason as `info`. So does a missing model pack: no pack has been published yet, and the agent runs on its statistical observers alone. |
| `[warn]` | Something to look at: a degraded collector, a model that the loader rejected, a stale or unreadable status file, no sink configured. |
| `[FAIL]` | The agent cannot do its job: no collector has a data source (usually `/proc` is not mounted where `paths.proc` points), or the model pack is present but its manifest is invalid. |

The collectors run once, so rate metrics have no value yet and `disk` says so. The `environment` line is what detection found. [deployment.md](deployment.md#cloud-notes) explains it for AWS, GCP and Azure.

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
