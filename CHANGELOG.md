# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The project will follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html) once it has a release. Nothing has been released yet, so everything built so far is listed under Unreleased.

## [Unreleased]

### Added

- Measurement types for samples: timestamps, metrics with a kind and a unit, labels, series keys and samples (`sysora-telemetry`).
- A bounded in-memory series store with ring buffers, a series limit, eviction of series that stopped reporting, and windows with mean, standard deviation, median, MAD, minimum, maximum and a least-squares trend (`sysora-event-engine`).
- `HostPaths`, which lets the agent read `/proc`, `/sys` and a root directory from other locations, so a container can observe its node through host mounts (`sysora-host`).
- Offline detection of the cloud provider, the orchestrator, the container runtime and virtualization, from DMI files, `/proc`, cgroup text and environment variables, with no call to a metadata service (`sysora-cloud`).
- Thirteen collectors over procfs, sysfs and cgroup v2, producing 80 metrics, with failure isolation and backoff per collector (`sysora-collectors`).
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
- A CI workflow for formatting, clippy, tests, docs, the minimum Rust version 1.88 and cargo-deny, and a release workflow for musl tarballs and a multi-architecture image. The release workflow has not run.
- `sysora-ml`, Python tooling that builds and verifies model packs, with a contract test against the Rust loader (`ml/`).
- A `Makefile` with targets for build, test, lint, docs, cargo-deny, the container image and a footprint measurement, which `scripts/footprint.sh` runs against a release binary.
- Documentation: references for configuration and the command line, guides for deployment and observers, a metric catalog, [ADRs 0007 to 0009](docs/adr/README.md), `SECURITY.md` and development notes in `CONTRIBUTING.md`.

[Unreleased]: https://github.com/cspatric/sysora/commits/main
