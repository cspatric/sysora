# Sysora

**Autonomous infrastructure intelligence for Linux servers.**

> **Status: a proposal with one part built.** The per-host observer agent, version `0.1.0-alpha.4`, exists and runs, and its pre-release is on GitHub and on `ghcr.io`, while the npm packages are published by hand after the release, see [Publishing to npm](docs/distribution.md#publishing-to-npm). The rest is built as libraries and commands behind Cargo features that are off by default, so no release contains it: the Hub and its Console, the harness and its executor, the Reasoner and the Coder. None of the parts that talk to a model was run against a real model. The project has trained no language model, the only trained models are the three small ones of the `sysora-trained` pack, with Lab evidence only, and nothing is published to crates.io. Every performance figure in this repository is an experimental *target*, not a result. See [What works today](#what-works-today) and [docs/roadmap.md](docs/roadmap.md) for what is built, what is planned and in what order.

Sysora is a planned open-source, local-first, cloud-independent platform that turns Linux servers into a network of distributed intelligence. It aims to continuously observe hosts, predict failures, diagnose root causes, propose and (when explicitly authorized) execute remediations, verify the outcome, and communicate incidents — while connecting infrastructure signals to source code without ever changing production arbitrarily.

It is also meant to be a showcase of applied engineering: systems programming, applied ML, model training, big-data pipelines, local inference, security and reproducible research. It is explicitly **not** an LLM wrapper.

## What works today

The v0.1 observer agent is one Rust binary, `sysora`. It only reads the host. A few commands write, and only when you run them: `sysora init` writes a configuration file after you confirm it, `sysora agent start` writes the log of the agent it starts, `sysora service install` writes a systemd unit in the home directory of the user, and `sysora models install` and `sysora models pull` copy a model pack. `sysora reload` and `sysora stop` send a signal to the running agent.

- **Collects.** 13 collectors read procfs, sysfs and cgroup v2, every 10 seconds by default: memory, vmstat, pressure, load, uptime, CPU, filesystems, disks, network interfaces, TCP, kernel limits, cgroups and the agent's own process. They produce 82 metrics, listed in [docs/observability.md](docs/observability.md#what-the-v01-agent-collects). Optional collectors for the kernel log, deeper memory, CPU, disk and network data, systemd units derived from cgroups, hardware, HTTP checks and Git metadata, an opt-in scan of the processes and the discovery of cgroups are off by default, see [Optional collectors](docs/observability.md#optional-collectors) and [The process scan](docs/observability.md#the-process-scan). A governor gives each source its own cadence and a budget, see [docs/budgets.md](docs/budgets.md).
- **Detects.** Threshold, forecast, anomaly and shift detectors, with 47 default rules, hysteresis and incidents grouped by domain. The rules are in [docs/configuration.md](docs/configuration.md#default-rules) and can be changed in the configuration file.
- **Runs small models as observers.** A model pack format, a loader that checks a SHA-256 digest and a memory budget, a pure Rust inference and the model observer exist. The pack `sysora-trained` holds three small perceptrons, 69 KiB in all, trained on Lab runs, and the npm packages, the release tarballs and the container image carry it from `0.1.0-alpha.3`. On a held-out Lab host `nano-memory` finds memory leaks that the default rules miss, and `nano-cpu` and `nano-io` find the same faults as the rules, sooner. Nothing yet shows how they do on production hosts ([the model card](models/sysora-trained/README.md)). A missing or tampered model is rejected and the agent keeps running ([docs/observers.md](docs/observers.md)).
- **Reports.** Findings and incidents are JSON lines on stdout and, optionally, in a rotating file. Logs go to stderr. A status file and `sysora health` serve as a container probe.
- **Knows where it runs.** It detects the cloud provider, the orchestrator, the container runtime and virtualization offline, with no call to a metadata service. A container can observe its node through host mounts.
- **Is configured by one strict TOML file.** Unknown keys are errors, and every key has a default except the few that the reference marks as required, such as the `kind` of a sink and the identity of a custom rule ([docs/configuration.md](docs/configuration.md)). `sysora init` writes that file with a guided setup, for the settings that exist today ([docs/cli.md](docs/cli.md#init)).
- **Has packaging files.** A `Dockerfile`, a hardened systemd unit and a Kubernetes DaemonSet are in the repository, with CI and release workflows. The pre-release `v0.1.0-alpha.4` has static binaries for x86_64 and aarch64 and the image `ghcr.io/cspatric/sysora:0.1.0-alpha.4`, each with the model pack. The manifests have not been run on a cluster ([docs/deployment.md](docs/deployment.md)).

The agent has not been benchmarked. A first smoke measurement on one machine, with no model pack and no workload, shows about 6 MiB of resident memory and 0.03% of one core at the default interval. The memory is 0.9 MiB to 1.3 MiB more than v0.1 and misses the M0 target of 0.5 MiB ([docs/observability.md](docs/observability.md#the-probe-pool)). The targets for a 4 GB host under a real workload are still unmeasured.

## Built behind features, and what does not exist yet

The release binaries, the npm packages and the image are built with the default features. These capabilities are in the source tree behind Cargo features that are off by default, so a release does not contain them, and a build from source turns them on:

- `uplink` and `hub`: the agent's link to the Hub over mutual TLS 1.3, which sends status snapshots and case files, and the Hub with its store, its read API on a Unix socket and for operators over mutual TLS, the read-only Console `sysora hub console` and the Rust and Node SDKs ([docs/hub.md](docs/hub.md), [docs/console.md](docs/console.md)). `notify` and `otel` add incident notifications (webhook, Slack, Teams, PagerDuty) and OpenTelemetry export to the Hub. The agent needs neither.
- `intelligence`: model providers (OpenAI-compatible endpoints, Ollama, Anthropic, Bedrock and a local GGUF model), credential references and the provider commands ([docs/cli.md](docs/cli.md#model-providers) and [docs/agent-runtime.md](docs/agent-runtime.md)).
- `harness`: the keyed audit chain, the operator policy file, typed tools, sessions and an executor with four actions. Nothing acts until the operator writes a policy file ([docs/security.md](docs/security.md#built-so-far)).
- `code`, `sandbox` and `mcp`: read-only repository search, confined execution and an MCP client and a read-only MCP server ([docs/sandbox.md](docs/sandbox.md)).
- `registry-http`: `sysora models pull` from an HTTPS source, with signature checks.
- `reasoner`: `sysora reason`, which reads a case file, asks a language model for a diagnosis and checks every claim of the answer in code, and `sysora reason eval` ([docs/investigation.md](docs/investigation.md#the-reasoner)).
- `coder`: `sysora fix`, which works from an incident in a private copy of a repository and writes a patch, a report and a review outside it, and `sysora fix eval` ([docs/agent-runtime.md](docs/agent-runtime.md#sysora-coder)).
- `dbus` and `journal`: the optional `systemd-units` collector over a read-only D-Bus client, and the optional `journal` collector ([docs/observability.md](docs/observability.md#optional-collectors)).
- `sign`: `sysora models keygen` and `sysora models sign`.

An entity graph, typed read-only probes and a bounded investigation of open incidents are in the default binary and off by default ([docs/investigation.md](docs/investigation.md)). The Lab injects the faults of a catalog of 22, 20 of which run on an ordinary laptop, on a disposable host, and the Bench scores detectors on its runs ([docs/bench.md](docs/bench.md)).

These do not exist: eBPF collection ([ADR 0027](docs/adr/0027-ebpf-not-built-until-it-can-be-compiled-and-run.md)), a language model trained by the project, a Reasoner that a Hub hosts, a Console with authentication or live updates, an executor authority of the Hub and the scaling of the Hub, an SDK that is published to npm or that streams, and release artifacts that are signed by a pipeline, because the signing steps of the release workflow have not run on a tag. The agent does not start the event sources of the watch module yet. [docs/roadmap.md](docs/roadmap.md) has the checklist and the milestones after it.

## Quick start

With Node 20 or newer on Linux, install the pre-release from npm and check the host:

```console
$ npm install -g sysora@next
$ sysora version
$ sysora doctor
```

This is a pre-release, and `@next` installs `0.1.0-alpha.4` once the three packages have that version. On 2026-12-28 `@sysora/cli-linux-x64` had `0.1.0-alpha.3` and the other two packages had only `0.1.0-alpha.1`, see [Publishing to npm](docs/distribution.md#publishing-to-npm). npm runs no install script, so nothing is configured when the package is installed, and `sysora doctor` makes no network call. The package carries the model pack `sysora-trained`, and the agent loads it with no configuration. `0.1.0-alpha.1`, which `@next` installs until the newer packages are published, has neither the pack nor `sysora init`, the first-run menu, `sysora agent start`, `sysora stop`, `sysora incidents`, `sysora diagnose`, `sysora models install` and `sysora completions`.

`sysora init` asks a few questions about the host and writes a configuration file, and it offers only the settings that the agent reads today. Run `sysora` alone on a terminal before any configuration file exists, and it opens a menu with the same setup, a host check and the list of commands. To build from source instead, you need Linux and a Rust toolchain of version 1.89 or newer. A build from source carries no model pack: `sudo target/release/sysora models install models/sysora-trained` puts the one in the repository in `/usr/share/sysora/models`.

```console
$ git clone https://github.com/cspatric/sysora
$ cd sysora
$ cargo build --release -p sysora-cli
$ target/release/sysora init
$ target/release/sysora snapshot --match mem
$ target/release/sysora doctor
$ target/release/sysora run
```

- `sysora init` writes the configuration file: `~/.config/sysora/sysora.toml` for a regular user, `/etc/sysora/sysora.toml` for root. Every command finds that file without `--config`.
- `sysora snapshot` collects twice, one second apart, and prints what the collectors see. `--match` keeps the metrics whose name starts with a prefix.
- `sysora doctor` checks the configuration, detects the environment, runs every collector once, and looks at the model pack, the status file and the sinks. It makes no network call.
- `sysora run` starts the agent and runs until you press Ctrl-C. Records go to stdout and logs to stderr. A healthy host prints no records.
- `sysora agent start` starts the agent in the background and returns when it has reported its status. It refuses, and starts nothing, when the user cannot write the status file. `sysora status` shows what the agent reports, and `sysora stop` stops it. The agent's output goes to a log file in the state directory.
- `sysora diagnose` runs a short check of the host without a running agent and prints what the observers found. It writes nothing.

Without a configuration file the agent writes its status file to `/run/sysora/status.json`. A normal user cannot write there, so `run` warns that health probes will fail, and carries on, and `agent start` exits 1 and starts nothing. The file that `sysora init` writes for a regular user points the status file to a directory that the user owns. To do the same by hand, name a file you can write in a configuration file:

```toml
[status]
path = "/tmp/sysora-status.json"
```

Then run `sysora run --config sysora.toml` in one terminal, and `sysora status --config sysora.toml` in another. [docs/cli.md](docs/cli.md) is the command reference.

**Pre-release binary.** The [release](https://github.com/cspatric/sysora/releases/tag/v0.1.0-alpha.4) has a static binary for x86_64 and one for aarch64, each in a tarball with the model pack in `share/sysora/models`. Download the tarball and its `.sha256` file, check it with `sha256sum --check`, which shows that the download is whole and not who published it, because the releases up to `v0.1.0-alpha.3` are not signed, unpack it and run `./sysora doctor` in that directory. `sudo ./sysora models install share/sysora/models` puts the pack in `/usr/share/sysora/models`, where the agent looks for it. [docs/deployment.md](docs/deployment.md#bare-metal-or-vm-with-systemd) covers the systemd install.

**npm.** `npm install -g sysora@next` installs a Node launcher and the static binary for the CPU of the host, x86_64 or aarch64, and needs Node 20 or newer. Use `@next` while every version is a pre-release. It runs no install script, so nothing is configured by the install. The launcher stays resident next to the binary, so run the native binary as a service ([docs/distribution.md](docs/distribution.md#binaries-and-npm)).

**Docker.** `docker pull ghcr.io/cspatric/sysora:0.1.0-alpha.4` pulls the pre-release image, which carries the model pack, and `make docker` builds `ghcr.io/cspatric/sysora:dev`. [docs/deployment.md](docs/deployment.md#containers-with-docker) shows how to run it read only, and how to observe the host from a container.

**Kubernetes.** `deploy/kubernetes/` holds a DaemonSet that observes each node, with a kustomization that points to the pre-release image. Run `kubectl apply -k deploy/kubernetes`. Read [the security trade-offs of host mounts](docs/deployment.md#security-trade-offs-of-host-mounts) first.

**systemd.** `deploy/systemd/sysora.service` runs `sysora run` with hardening. [docs/deployment.md](docs/deployment.md#bare-metal-or-vm-with-systemd) lists the install steps. With no root access, `sysora service install` makes a systemd service of your user instead, see [docs/cli.md](docs/cli.md#service).

## Core principles

- **Rust for the runtime.** Daemon, CLI, collection, processing, gateway, orchestration and security are Rust. Python is used only for data preparation, training, evaluation and model export. The npm SDK may contain a minimal JS/TS layer.
- **Self-contained.** No Grafana, Prometheus, OpenTelemetry Collector, Loki, Kafka or cloud service is required. Sysora collects, stores, detects and shows incidents on its own ([ADR 0003](docs/adr/0003-self-contained-observability-stack.md)).
- **OpenTelemetry is optional.** Installing Sysora must produce value without instrumenting applications.
- **No mandatory LLM per host.** A single shared central model (for example a quantized ~4B model), a self-hosted endpoint, or an optional external API. Sysora also works with no LLM at all.
- **Small models included.** The install ships every small model and works offline from the first start. The only model-related setup is connecting the optional large model ([ADR 0006](docs/adr/0006-ship-small-models-with-the-install.md)). The models that exist are the three of `sysora-trained`, which the npm packages, the release tarballs and the container image carry.
- **Lightweight local agent**, including Ubuntu hosts with 4 GB RAM. Applications never depend on the agent to function. The footprint targets are validated only by a first smoke measurement so far ([docs/observability.md](docs/observability.md#first-measurement)).
- **Models are observers.** A model implements the same `Observer` trait as the statistical detectors and runs in the same pipeline, so a failing model cannot take the agent down ([ADR 0007](docs/adr/0007-models-and-detectors-as-observers.md)).
- **No external data upload by default.** The v0.1 agent makes no network call.
- **Progressive autonomy.** Typed actions, least privilege, auditing, and human approval for high-risk actions. Default level is observe-only, and v0.1 has no action to approve.

## Architecture at a glance

```mermaid
flowchart TD
  A[Linux / applications / containers] --> B[Sysora Agent - Rust]
  B --> C[Normalization, aggregation, ring buffer]
  C --> D[Micro-agents: ML and statistics]
  D --> E[Structured incident]
  E --> F[Sysora Hub: gateway and correlation]
  F --> G[Investigation orchestrator]
  G --> H[Central local LLM or optional API]
  H --> I[Typed action plan]
  I --> J[Independent policy engine]
  J --> K[Restricted executor or code sandbox]
  K --> L[Verification, audit, notification]
  L --> M[Dataset of validated experiences]
```

The default agent implements the part from the host to the structured incident, and writes the incident as a record. The Hub and its Console, the harness, the executor, the code tools, the Reasoner and the Coder are built behind features that are off by default, and none of the parts that talk to a model was run against a real model. Details in [docs/architecture.md](docs/architecture.md), and the round that the agent runs in [The agent round](docs/architecture.md#the-agent-round).

## Command line

These commands exist. [docs/cli.md](docs/cli.md) has the options, the output and the exit codes.

| Command | What it does |
|---|---|
| `sysora init` | Create a configuration file with a guided setup |
| `sysora` | With no argument, on a terminal, before any configuration file exists: a menu to set up, check the host or list the commands. Otherwise it prints the help |
| `sysora agent start` | Start the agent in the background and wait until it reports |
| `sysora agent stop`, `sysora stop` | Ask the agent to stop and wait until it has |
| `sysora service install`, `sysora service uninstall`, `sysora service status` | Run the agent as a systemd service of the current user, with no root access |
| `sysora run` | Run the agent until SIGINT or SIGTERM |
| `sysora reload` | Ask the running agent to read its configuration again and report the result |
| `sysora snapshot` | Collect twice and print what the collectors see |
| `sysora status` | Print the status file of a running agent |
| `sysora incidents` | List the incidents the agent opened, or show one in detail |
| `sysora diagnose` | Run a short check of this host and print what the observers find |
| `sysora health` | Probe for containers and Kubernetes |
| `sysora doctor` | Check the configuration, the host and the model pack |
| `sysora config check`, `sysora config show`, `sysora config schema` | Validate the configuration, print the effective one, or print its JSON Schema |
| `sysora models list`, `sysora models verify` | List the models of the pack, or verify their digests |
| `sysora models install` | Verify a pack in a directory and copy it to the model directory |
| `sysora models pull` | Fetch a pack from a pinned source, verify its signature and digests and install it. A remote source needs the `registry-http` feature |
| `sysora models keygen`, `sysora models sign` | Make an Ed25519 signing key, and sign the manifest of a pack with it. Builds with the `sign` feature only |
| `sysora replay` | Run the analysis again over a recorded trace |
| `sysora trace` | Summarise a recorded trace |
| `sysora predict` | Forecast when a series of a recorded trace reaches its limit, with a range and a confidence label, or say why there is no answer |
| `sysora redact` | Mask secrets in text read from standard input |
| `sysora completions` | Print the completion script of bash, elvish, fish, PowerShell or zsh |
| `sysora version` | Print the version and the build target |

`sysora agent start`, `sysora stop`, `sysora reload`, `sysora status` and `sysora health` find the agent through the status file, so they need `[status] enabled = true`, which is the default. `sysora init`, the menu, `sysora agent start`, `sysora stop`, `sysora incidents`, `sysora diagnose`, `sysora models install` and `sysora completions` came in `0.1.0-alpha.2`, and the `0.1.0-alpha.1` binaries do not have them. `sysora service` and `sysora predict` came in `0.1.0-alpha.4`, and the binaries of the earlier releases do not have them.

### Commands of builds with features

These commands exist in the source tree and are not in the release binaries, because they need a Cargo feature that is off by default. `sysora --help` lists only what the build has, and a command whose feature is missing exits 1 and names the feature.

| Feature | Commands |
|---|---|
| `uplink`, `hub` | `sysora hub start`, `status`, `tenants`, `enroll`, `revoke`, `hosts`, `incidents`, `case`, `join`, `agent-status` and `console` |
| `notify`, `otel` | `sysora hub notify` and `sysora hub otel` |
| `intelligence` | `sysora config provider`, `sysora config agent` and `sysora provider test`, and a provider step in `sysora init` |
| `harness` | `sysora audit`, `sysora policy`, `sysora action` and `sysora session` |
| `code`, `sandbox`, `mcp` | `sysora code`, `sysora sandbox` and `sysora mcp` |
| `reasoner` | `sysora reason` and `sysora reason eval` |
| `coder` | `sysora fix` and `sysora fix eval` |

### Commands that do not exist

- `sysora models pull reasoner-4b` does not work because the project has no registry that holds a Reasoner. `sysora models pull` fetches a pack from a source that you name and pin.

## Crate map

The workspace has 50 crates, and [docs/modules.md](docs/modules.md#what-exists) lists each with its role, its Sysora dependencies and its size. They fall into these groups, and the host binary links only the first.

| Group | Crates |
|---|---|
| Host plane | `sysora-telemetry`, `-host`, `-event-engine`, `-collectors`, `-cloud`, `-observers`, `-models`, `-graph`, `-probes`, `-cognition`, `-agent`, `-redact`, `-trust`, `-registry`, `-schema`, `-dbus`, `-prompt` and `-cli` |
| Hub | `sysora-protocol`, `-transport`, `-spool`, `-uplink`, `-hub`, `-notify`, `-otel`, `-sdk` and `-console` |
| Intelligence and execution planes | `sysora-secret`, `-provider` and its adapters, `-intelligence`, `-audit`, `-tool`, `-policy`, `-evidence`, `-harness`, `-executor`, `-code`, `-sandbox`, `-mcp`, `-reasoner` and `-coder` |
| Tooling | `sysora-lab` and `sysora-fixtures` |
| Python | [`sysora-ml`](ml/README.md): builds and verifies model packs, evaluates detectors on recorded runs, trains small models and prepares the data for the language models. It trained the pack in [`models/sysora-trained`](models/sysora-trained/README.md) |

`deploy/` holds the systemd unit, the example configurations and the Kubernetes manifests. `models/` holds the model pack `sysora-trained` and its card, and `scripts/` the Lab scripts and the measurement scripts. `packages/npm/` holds the npm launcher and the scripts that stage and publish the npm packages ([packages/npm](packages/npm/README.md)).

## Documentation

| Document | Contents |
|---|---|
| [docs/vision.md](docs/vision.md) | Goals, non-goals, principles and the central research question |
| [docs/architecture.md](docs/architecture.md) | Components, what exists today, the agent round, Hub, scaling and failure behavior |
| [docs/observability.md](docs/observability.md) | Data sources, the metric catalog of the v0.1 agent, the event pipeline and adaptive observability |
| [docs/observers.md](docs/observers.md) | How detectors and models plug into the agent, incidents, records and the model pack format |
| [docs/models.md](docs/models.md) | Micro-agents, model tiers, the 100 MB host budget, training and publication |
| [docs/third-party-models.md](docs/third-party-models.md) | License review of candidate third-party models, pinned revisions and usage patterns |
| [docs/configuration.md](docs/configuration.md) | Every key of `sysora.toml`, the default rules and custom rules |
| [docs/recording.md](docs/recording.md) | The recorder, the trace format and `sysora replay` |
| [docs/evaluation.md](docs/evaluation.md) | Scoring a detector on a recorded run, with the baseline B1 |
| [docs/training.md](docs/training.md) | Training a small model on recorded runs with `sysora-ml` |
| [docs/features.md](docs/features.md) | The versioned feature specification that the Rust runtime and the Python training share |
| [docs/datasets.md](docs/datasets.md) | Data cards, trajectories and the gates a dataset passes before it trains a model |
| [docs/lm-training.md](docs/lm-training.md) | The data side and the entry points for training a language model, and what was never run |
| [docs/model-training-plan.md](docs/model-training-plan.md) | The plan for the first host models and how it was carried out |
| [models/sysora-trained](models/sysora-trained/README.md) | The card of the model pack that ships: data, results and limits |
| [docs/cli.md](docs/cli.md) | The `sysora` commands, their output and exit codes |
| [docs/deployment.md](docs/deployment.md) | systemd, Docker and Kubernetes, probes, sizing and host-mount trade-offs |
| [docs/hub.md](docs/hub.md) | The Hub: protocol, enrollment, store, read API, operators, notifications and OpenTelemetry export |
| [docs/console.md](docs/console.md) | The read-only Console of a Hub, its limits, controls and measurements, and the SDKs |
| [docs/investigation.md](docs/investigation.md) | Probes, the case file, the bounded investigation and the Reasoner |
| [docs/sandbox.md](docs/sandbox.md) | Confined execution tiers, the code tools and the MCP server |
| [docs/bench.md](docs/bench.md) | The Lab, the Bench and its baselines |
| [docs/security.md](docs/security.md) | Autonomy levels, remediation safety, threat model and privacy |
| [docs/distribution.md](docs/distribution.md) | Release channels, packaging, license proposal and install safety |
| [docs/releasing.md](docs/releasing.md) | How a version is released: the pull request, the tag, the workflow, npm and the checks |
| [docs/roadmap.md](docs/roadmap.md) | Two tracks of milestones with experiments, acceptance criteria and budgets, and the v0.1 checklist |
| [docs/gap-analysis.md](docs/gap-analysis.md) | What v0.1 has and lacks against the autonomy and agent runtime direction, and a metric correctness audit |
| [docs/autonomy.md](docs/autonomy.md) | Perception, entities and the knowledge graph, host agents and active perception |
| [docs/budgets.md](docs/budgets.md) | The resource envelope, the cost classes of sources and the governor |
| [docs/agent-runtime.md](docs/agent-runtime.md) | Model providers, the harness, tools, the Coder, MCP and trajectory training |
| [docs/modules.md](docs/modules.md) | The crate map, layers and the dependency rules that keep the host agent small |
| [docs/threat-model.md](docs/threat-model.md) | Assets, adversaries, threats, security requirements and security tests |
| [docs/research-plan.md](docs/research-plan.md) | The benchmark, baselines and experiments, with datasets and reference models |
| [docs/related-work.md](docs/related-work.md) | What comparable projects do and what Sysora has to prove |
| [docs/naming.md](docs/naming.md) | Availability of the name Sysora on registries, GitHub and domains |
| [docs/adr/](docs/adr/README.md) | Architecture Decision Records |
| [SECURITY.md](SECURITY.md) | How to report a vulnerability |
| [CHANGELOG.md](CHANGELOG.md) | What changed |
| [CONTRIBUTING.md](CONTRIBUTING.md) | Development, commit and documentation conventions |
| [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) | How we expect people to behave in the project, and how to report a problem |

The original (Portuguese) specification that these documents are derived from is kept in [Sysora.md](Sysora.md).

## Open items

- The name **Sysora** was looked up on registries, GitHub and domains on 2026-12-11 ([naming](docs/naming.md)). The registry names were free then, and the project now publishes the npm packages `sysora`, `@sysora/cli-linux-x64` and `@sysora/cli-linux-arm64` and the image `ghcr.io/cspatric/sysora`. The GitHub account name and the common domains are taken, other products use the name, and no trademark search has been made.
- Sysora's own code and documentation are licensed under Apache-2.0 ([LICENSE](LICENSE), [ADR 0005](docs/adr/0005-single-monorepo-under-apache-2-0.md)). The weights of `sysora-trained` are Apache-2.0 too. `deny.toml` checks the licenses of the Rust dependencies in CI, the npm packages depend only on each other, and the direct dependencies of the training tools are recorded in [third-party models](docs/third-party-models.md#used-for-training). Datasets and the dependencies of those dependencies are not reviewed.
- Model candidates and external datasets must have their licenses and current revisions verified before use. A first metadata check is in [third-party models](docs/third-party-models.md#additions-of-2026-12-11) and the [research plan](docs/research-plan.md#datasets-and-reference-models).
