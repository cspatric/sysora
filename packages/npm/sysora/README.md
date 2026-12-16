# sysora

Sysora is a read-only observer for Linux hosts. It reads procfs, sysfs and cgroup v2, keeps a bounded history of every series, and writes findings and incidents as JSON lines. It needs no OpenTelemetry collector, Grafana, Prometheus or network access.

This package installs the `sysora` command. The command is a small Node launcher that starts the native binary shipped in a platform package, `@sysora/cli-linux-x64` or `@sysora/cli-linux-arm64`. The binary is statically linked, so it runs on glibc and musl distributions alike.

## Install

```bash
npm install -g sysora
sysora init
sysora doctor
```

While the versions are prereleases, ask for the `next` tag: `npm install -g sysora@next`.

`sysora init` asks a few questions about the host and writes a configuration file. Installing runs no script, so the setup starts when you run `sysora`: with no argument, on a terminal, before any configuration file exists, it opens a menu that offers the setup and a host check.

Requirements: Linux on x86_64 or aarch64, and Node.js 20 or later for the launcher. Installing on another operating system fails with an `EBADPLATFORM` error.

Installing runs no script and downloads nothing beyond the npm packages. Do not install with `--omit=optional`: the native binary is an optional dependency, and the launcher stops with a message that says so when it is missing.

## Use

```bash
sysora snapshot
sysora run
sysora status
```

`sysora run` keeps going until SIGINT or SIGTERM. The agent reads the file named by `--config` or `SYSORA_CONFIG`. Without either, it reads the first file that exists of `$XDG_CONFIG_HOME/sysora/sysora.toml` or `~/.config/sysora/sysora.toml` (root never reads it) and `/etc/sysora/sysora.toml`. It runs read-only and does not execute commands on the host.

The launcher forwards its arguments to the binary without a shell. It passes SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGUSR1, SIGUSR2 and SIGALRM to the binary, and it exits with the same status, or ends with the same signal. Arguments must be valid UTF-8: Node decodes them before the launcher sees them, so other bytes reach the binary as U+FFFD.

## Running as a service

Run the native binary under a service manager, not the launcher.

- The launcher stays resident next to the binary. A launcher started by Node 22.22.2 held about 44 MiB of resident memory.
- Under `MemoryDenyWriteExecute=yes`, the setting of the hardened unit in the repository, Node stops at startup with a fatal V8 error.
- `nohup sysora run` does not protect the binary from a hangup. The binary starts with default signal dispositions, so an ignored SIGHUP is not inherited, and the launcher passes on the SIGHUP that it receives.

The release tarballs and the container image carry the binary without Node. The platform package that npm installs for the launcher holds the same file.

## Models

The platform package carries the model pack `sysora-trained`: three small neural networks, `nano-memory`, `nano-cpu` and `nano-io`, 69 KiB in all. The agent loads them at start next to its statistical rules, with no download, and `sysora models list` shows them. They need the default interval of 10 seconds, and the agent refuses them at any other interval. They were trained and tested on faults injected in four virtual machines, not on production hosts. The model card has the data, the results and the limits: https://github.com/cspatric/sysora/blob/main/models/sysora-trained/README.md

A configuration that sets `models.dir`, or a pack installed in `/usr/share/sysora/models`, takes the place of this one.

## What this release does not include

Remediation, the Hub and the Reasoner do not exist yet.

## Documentation

- Commands: https://github.com/cspatric/sysora/blob/main/docs/cli.md
- Configuration: https://github.com/cspatric/sysora/blob/main/docs/configuration.md
- Deployment, including systemd and Kubernetes: https://github.com/cspatric/sysora/blob/main/docs/deployment.md
- Source and issues: https://github.com/cspatric/sysora

Licensed under Apache-2.0.
