# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The project follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). Version 0.1.0-alpha.1 is the first release, and until 1.0 anything can change between versions.

## [Unreleased]

### Added

- A release runbook, `docs/releasing.md`: the version pull request, the tag, the workflow, publishing to npm, the checks afterwards and what cannot be undone.
- `sysora init`, a guided setup that writes the configuration file. On a terminal it shows a banner, looks at the host while a spinner turns, and asks for the interval, the collectors, the container groups, the sinks, the status file, the recorder, the log level and format, and the memory for models. It asks only for settings that the agent reads today, so it offers no provider, credential or authority setting. The file lists only what differs from the defaults, is parsed back and compared before anything is written, and is written atomically. An existing file is replaced only with `--force` or after a confirmation, and a backup named `<file>.bak-YYYYMMDD-HHMMSS` is kept. `--non-interactive` builds the same file from the defaults and the options `--interval`, `--collectors`, `--sink`, `--sink-path`, `--status-path`, `--no-status`, `--record`, `--record-path`, `--log-level` and `--log-format`, which are a usage error without it, `--dry-run` prints it, and `--output` chooses where it goes. Without a terminal and without `--non-interactive` it refuses. It does not load the current configuration, so it works when that file is broken (`sysora-cli`).
- A menu on a first run. `sysora` with no argument, on a terminal, with `SYSORA_CONFIG` unset and no configuration file in any place of the search, offers to set up Sysora, check the host, show the commands or exit. npm runs no install script, so this is what a person sees after `npm install -g sysora@next`. Every other invocation behaves as before (`sysora-cli`).
- `sysora-prompt`, the terminal prompts of the setup: single and multiple choice, yes or no and text input with validation, a spinner for a running task, an animated banner, and a scripted terminal with a virtual screen, so that every path is tested without a terminal. It adds no package to the lock file besides itself, and only `sysora-cli` depends on it (`sysora-prompt`).
- A user configuration file. The commands look for `$XDG_CONFIG_HOME/sysora/sysora.toml` or `~/.config/sysora/sysora.toml` before `/etc/sysora/sysora.toml`, and root never reads the user file. A file that is found and is invalid is an error and never falls through to the next one (`sysora-cli`).

### Changed

- The Kubernetes kustomization pins the image to the pre-release `0.1.0-alpha.1` instead of a placeholder tag.
- `sysora doctor` shows the configuration line as information when no configuration file was found, as `` built-in defaults, no file found, `sysora init` creates one ``, and as a pass only when a file was loaded. The counts in its summary change with it (`sysora-cli`).
- A command that the user cancels exits with 130. Only the setup of `sysora init` and the menu can be cancelled, with Esc, Ctrl-C, SIGINT, SIGTERM or SIGHUP, and they write nothing (`sysora-cli`).

### Fixed

- The read-only container examples in the deployment guide mount `/run/sysora` with `uid=65532,gid=65532`. Without those options the agent could not write its status file in the volume, and the health check never passed.
- The filesystem collector no longer reports itself degraded when an agent that is not root cannot read the overlay mount of a container, which happens when the container runtime keeps its storage outside `/var/lib/docker`. Such an overlay other than `/` is still noted as denied on its series, but it does not mark the collector degraded or count in the totals of a degradation. A denied `/` and every other failure are reported as before (`sysora-collectors`).
- `sysora doctor` reports a missing model pack as information and not as a warning, because no pack has been published and the agent then runs on its statistical observers alone. A pack that is present but invalid still fails the check, and a model that the loader rejects still warns (`sysora-cli`).

## [0.1.0-alpha.1] - 2026-12-14

### Added

- `pressure.some_stall_percent` and `pressure.full_stall_percent`, the share of each interval in which tasks were stalled, computed from the cumulative `total` of the pressure files. The default `cpu.pressure` rule reads it instead of the kernel's ten second average, which the first measurement showed to be slow to rise (`sysora-collectors`, `sysora-observers`).
- npm packaging in `packages/npm`: the `sysora` launcher, one package with the static binary per platform, a build script that stages them from the release tarballs after checking checksum and ELF header, a publish script that publishes them in order and waits for the registry, tests that run in CI, and an `npm` job in the release workflow that publishes with provenance after an approval. The three packages of this version were published by hand on 2026-12-14, and the `npm` job has not run.
- Measurement types for samples: timestamps, metrics with a kind and a unit, labels, series keys and samples (`sysora-telemetry`).
- A bounded in-memory series store with ring buffers, a series limit, eviction of series that stopped reporting, and windows with mean, standard deviation, median, MAD, minimum, maximum and a least-squares trend (`sysora-event-engine`).
- `HostPaths`, which lets the agent read `/proc`, `/sys` and a root directory from other locations, so a container can observe its node through host mounts (`sysora-host`).
- Offline detection of the cloud provider, the orchestrator, the container runtime and virtualization, from DMI files, `/proc`, cgroup text and environment variables, with no call to a metadata service (`sysora-cloud`).
- Thirteen collectors over procfs, sysfs and cgroup v2, producing 82 metrics, with failure isolation and backoff per collector (`sysora-collectors`).
- Model packs: a `manifest.toml` of schema 1 with `safetensors` weights for multilayer perceptrons, SHA-256 verification before any weight is read, a memory budget, pure Rust inference, and a reason for every rejected model (`sysora-models`). No trained model exists.
- The `Observer` trait and the `Pipeline`, which runs observers in a fixed order and isolates panics, disabling an observer after three in a row (`sysora-observers`).
- Threshold, forecast, anomaly and shift detectors, with hysteresis counted in rounds, and 47 default rules.
- A model observer that publishes the `model.score` series and raises findings through the same hysteresis as the other detectors.
- An incident tracker that groups findings into one open incident per domain, with a cooldown before an incident is resolved.
- The agent loop: a fixed-deadline schedule that skips missed rounds, ten vitals that the agent publishes about itself as series, and graceful shutdown on SIGINT and SIGTERM (`sysora-agent`).
- Records as JSON lines for findings and incidents, written to stdout or to a size-rotated file, with the resource labels of the host.
- A status file, written atomically each round, that `sysora status` and `sysora health` read.
- An embedding hook, `AgentBuilder::observer`, to add an observer to the agent from another program, with an example in `crates/agent/examples/custom_observer.rs`.
- A strict TOML configuration with per-key defaults and validation, in which unknown keys are errors ([ADR 0009](docs/adr/0009-toml-configuration.md)).
- The `sysora` command line: `run`, `snapshot`, `status`, `health`, `doctor`, `config check`, `config show`, `models list`, `models verify` and `version` (`sysora-cli`).
- A `Dockerfile` for a static musl binary in a distroless nonroot image, a hardened systemd unit, a Kubernetes DaemonSet with a kustomization, and example configurations in `deploy/`.
- A CI workflow for formatting, clippy, tests, docs, the minimum Rust version 1.88, cargo-deny, the Python checks of `ml/` on Python 3.11 and 3.13 and the npm package tests on Node 20, 22 and 24, and a release workflow for musl tarballs and a multi-architecture image, which first ran for the tag of this version.
- `sysora-ml`, Python tooling that builds and verifies model packs, with a contract test against the Rust loader (`ml/`).
- A `Makefile` with targets for build, test, lint, docs, cargo-deny, the container image and a footprint measurement, which `scripts/footprint.sh` runs against a release binary.
- Documentation: references for configuration and the command line, guides for deployment and observers, a metric catalog, [ADRs 0007 to 0009](docs/adr/README.md), `SECURITY.md` and development notes in `CONTRIBUTING.md`.
- A capability registry with six states and reason codes, for each collector and each signal, reported in the collection report, the status file and `sysora status`. A collector left out of the configuration is declared disabled ([ADR 0011](docs/adr/0011-explicit-data-quality-and-capability-registry.md)).
- Series states and observed windows that say ready, insufficient or unavailable, and an interruption of a series on a counter reset or a clock step.
- Evaluation outcomes per observer, evaluated, insufficient and unavailable, in the status file, and a freshness bound on `Update`.
- A schema version, a boot identifier and a sequence number in every record.
- Evidence windows on findings. A finding has a `windows` list with the extent of each series its verdict rested on: the metric and labels, the first and last timestamp, the number of points, and the interruption that cut the window when older points exist. The threshold detector lists the one or two points it read, the forecast, anomaly and shift detectors the whole window they observed, and the model observer one window per input of the model. A finding without a window leaves the field out, a record written before it still reads, and the record schema stays 2 (`sysora-observers`).
- A damaged-file robustness test for the collectors, with seeded mutations. `SYSORA_ROBUSTNESS_SEEDS` sets how many seeds it runs and `SYSORA_ROBUSTNESS_FIRST_SEED` the seed it starts from, and a failure names its seed and round, so the same damage can be made again.
- A nightly workflow, daily and on demand, that runs the damaged-file robustness test in release mode with 150,000 seeds, starting from a different seed each day or from the seed that is given when it is started by hand. It is random mutation testing and not coverage-guided fuzzing, and it has not run yet.
- `scripts/cross-check.sh`, also `make cross-check`, which compares the metrics of a host with `free`, `df`, `vmstat`, `iostat`, `ss` and `/proc`.
- `scripts/lab-run.sh`, which makes one recorded run with a known cause. It starts the agent with the recorder on at a one second interval, waits for a quiet lead period, injects one bounded fault, `cpu-burn` or `memory-cgroup`, or none, waits again, and writes the fault timeline and the alerts of a replay next to the trace. The fault is stopped on exit, also on failure, and `SYSORA_LAB_CONDITIONS` appends known conditions to the timeline.
- `scripts/lab-campaign.sh`, which runs `scripts/lab-run.sh` for a whole campaign: by default five runs of each of the two faults and three fault-free runs, in a fixed order and one directory per run. It refuses an output directory that is not empty, runs the remaining runs when one fails and exits with 1 at the end if any did.
- A recorder that writes the samples and series interruptions of every round to a trace, off by default, and the `sysora replay` and `sysora trace` commands that run the analysis again over one. A replay reproduces the records of the recorded run, byte for byte ([recording and replay](docs/recording.md), [ADR 0016](docs/adr/0016-traces-as-the-input-of-the-analysis.md)).
- `Agent::replay`, `AgentBuilder::replaying` and `sysora_agent::replay`, for feeding recorded rounds through an agent without reading the host.
- `sysora-ml evaluate` scores the alerts of a detector against a fault timeline, with recall, precision, false alarms per day and detection delay, bootstrap intervals from five runs and the reason when a value is unavailable. It includes the robust z-score baseline B1, a reader for traces and alerts, and a golden trace that pins the format for both languages.
- Known conditions in a fault timeline. A `[[condition]]` names alerts by domain, by metric or by both, with an optional time range, and a matching alert is ignored and counted apart, also inside a fault window, so that a real problem of the host is not scored as a false alarm. A condition that names neither a domain nor a metric is refused (`sysora-ml`).
- `sysora-ml compare` scores the alerts of a detector and of a baseline on the same runs and prints both tables with the difference of each statistic, paired by run. The interval of a difference resamples the runs of both sides together and needs five runs (`sysora-ml`).
- Tests that compare the guides with the code. The metric tables of `docs/observability.md` must list every metric of the collectors and of the agent with its kind and unit, and the default rule tables of `docs/configuration.md` and the number of default rules in its text must match the rules that the agent builds (`sysora-agent`).
- Wildcards in `collectors.cgroup.paths`. A `*` inside a path component matches any run of characters within it, and the pattern is expanded against the live cgroup tree on every round, so `system.slice/docker-*.scope` follows the containers that exist and survives a container being recreated. A directory is scanned for at most 4096 entries. A pattern that reaches that limit degrades the source with `limited`, and one that walks through a directory that the agent may not list degrades it with `permission_denied` (`sysora-collectors`).
- Container names, off by default. `[collectors.cgroup.names]` makes the cgroup collector ask the Docker Engine API, over a Unix socket, for the list of containers and add a `container` label to the series of each container scope. The lookup is bounded by a timeout, the names are cached, a container without one is looked up again at most once per `retry`, which is 30 seconds by default, and a failure leaves the series unnamed and degrades the source. `sysora config check` refuses an enabled table with an empty socket or a zero timeout. It was verified against Docker only, and access to the Docker socket is equivalent to root on the host.

### Changed

- Rates use a monotonic interval and not the wall clock.
- The detectors and the model observer hold an episode when a series is stale or has too little history since its last interruption, and no longer treat that as a quiet round that clears a finding.
- `Record` variants carry a `header` field, `TickReport` a `discontinuities` count, `ObserverStats` three outcome counters and `Update` a `max_age`. Status files written by earlier versions still load.
- `Finding` has a `windows` field, so code that builds one must give it (`sysora-observers`).
- A weight in a `safetensors` file that is not two-dimensional is refused with the new `WeightsError::NotMatrix`, which names the shape found, and no longer with a shape error that expected `[0, 0]` (`sysora-models`).
- `net.tcp_retransmit_percent` is measured against first-time data segments and only at 100 segments per interval or more.
- Mounts are probed on separate threads under a deadline, and the mount cap counts measured mounts.
- A round is split into collection and analysis, and `StatusReport` gained an optional `recorder` entry.
- Changes of the state of a single signal are logged at debug, because one denied mount used to produce a warning for each of its signals. The change of the collector that owns them is still logged at its level.
- A configured cgroup path that does not exist, or is not a directory, marks the cgroup source degraded with `not_present`, and cgroups left out by `max_cgroups` are reported with `limited`. Both used to disappear silently. The findings of a round form one note that names at most three paths and counts the rest.
- `CgroupCollector` no longer implements `Clone`, because it owns the state of the name lookup, and `serde_json` is a dependency of `sysora-collectors` and not only a development dependency.
- The npm build script reads each release tarball once, verifies the checksum on those bytes, extracts only the `sysora` member without its owner or mode, and refuses a binary that is a link or not a regular file. It reads the ELF program headers and refuses a binary that asks for a program interpreter, and the platform packages are marked `preferUnplugged`. The publish script publishes only the launcher and the platform packages of this project, once each, after it has checked the manifest, the staged directories and the SHA-256 of every binary against what the build recorded, and it waits for the registry for 900 seconds by default. The first publication used it.
- The release workflow stops in its first job when `Cargo.lock` does not agree with the manifests, builds and pushes the image only after both binaries have been built, and records owner and group 0 in the tarballs, where it recorded the user of the runner. The release job waits for the binaries and no longer for the image, so an image that fails does not stop the GitHub release or the npm job. It ran for the tag of this version, and its `npm` job was skipped.

### Fixed

- `pressure.full_*{resource="cpu"}` is no longer emitted at the system level, where the kernel documents it as undefined.
- The `cgroup="self"` series no longer describe the whole host when the agent reads the root cgroup.
- A counter reset or a clock step no longer discards the readings of other series, and a wrap of the disk time columns no longer drops the device for a round.
- An idle or iowait column that goes backwards no longer drops a CPU round.
- `agent.cpu_percent` and `agent.open_files` no longer carry a wrong value when the tick rate is missing or the directory handle is counted.
- A cgroup working set that cannot be computed is omitted and not shown as `memory.current`. An unlimited file table has no fill level. A kernel without `MemAvailable` still reports total and swap.
- A load average that is not finite or is negative is a parse error and no longer an infinite sample.
- Files larger than 8 MiB are refused.
- A file that gates one series and that the kernel refuses is reported as a `denied` signal with its path, and no longer treated as a missing file. In the cgroup collector a refused file degrades the source with the `permission denied` reason and the scope keeps its other readings.
- `sysora doctor` printed an empty detail for a collector that a note had degraded. It now prints the reason, as `sysora status` does.
- The npm launcher installed its signal handlers after it started the binary, so a signal that arrived first ended the launcher and left the binary running. It installs them first, and a binary that ends with SIGUSR1 gives the status 138 and no longer starts the Node inspector in the launcher.
- `scripts/lab-run.sh` read `SYSORA_LAB_CONDITIONS` only when it wrote the timeline, after the whole run, so an unreadable file lost the run. It now refuses that value with exit code 2 before it starts anything.

[Unreleased]: https://github.com/cspatric/sysora/compare/v0.1.0-alpha.1...HEAD
[0.1.0-alpha.1]: https://github.com/cspatric/sysora/releases/tag/v0.1.0-alpha.1
