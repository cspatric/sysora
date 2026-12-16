# Security policy

## Supported versions

Sysora has not reached 1.0. Until it does, only the latest commit on the `main` branch is supported. Fixes are not backported to older commits, tags or releases.

| Version | Supported |
| --- | --- |
| Latest `main` | Yes |
| Anything else | No |

## What Sysora does today

These facts define the attack surface a report is judged against.

- The agent is read only. It reads `/proc`, `/sys` and the cgroup v2 hierarchy, and it writes only its own records (to stdout and, optionally, a rotating file), its logs and its status file.
- It opens no port and makes no network call.
- It needs no capability and runs as an unprivileged user.
- One optional setting, `collectors.cgroup.names`, is off by default. When it is on, the agent sends a read request to the container runtime's Unix socket. That opens no port and makes no network call, but the permission to open a Docker socket is equivalent to root on the host.
- Remediation features do not exist. Sysora cannot restart a service, change a setting or run a command on a host.
- Components that the documentation describes as proposals, such as the Hub, the authenticated transport and the Reasoner, are not implemented.

## Reporting a vulnerability

Do not open a public issue, pull request or discussion for a suspected vulnerability.

Report it privately with GitHub private vulnerability reporting:

1. Open the Security tab of the repository at https://github.com/cspatric/sysora/security.
2. Choose **Report a vulnerability**.
3. Describe the problem and submit the form.

Helpful details:

- the version or commit (`sysora version`) and how it runs: npm package, release binary, systemd service, container or Kubernetes DaemonSet
- the steps or the proof of concept that reproduce the problem
- the impact as you understand it, and a suggested fix if you have one

If the form is not available to you, open a public issue that says only that you need a private channel for a security report, without any technical detail, and a maintainer will answer there.

## Scope

In scope:

- the `sysora` binary and the crates in this repository: agent, collectors, observers, event engine, models, cloud and host detection, and the command line
- the model pack integrity checks: any way to load a model file that fails its SHA-256 digest check, to bypass the memory budget, or to make the parser of a manifest or a weights file misbehave
- the npm launcher and the scripts that stage and publish the npm packages
- the container image, the Kubernetes manifests and the systemd unit, including hardening that does not take effect or settings that grant more access than they need
- the workflows in `.github`, for example script injection, token permissions that are too broad, or anything that could tamper with a release artifact

The DaemonSet shares the node's PID and network namespaces and mounts the node's filesystem read only so that it can observe the node. That is by design: a report should show access beyond it.

Out of scope:

- features that do not exist yet, including the Hub, authenticated transport, remediation and the Reasoner
- vulnerabilities in third-party dependencies that Sysora cannot reach: report them upstream, and tell us if a release ships an affected version
- problems that require an attacker who is already root on the host, or who can already change the configuration file, the model pack together with its manifest, or the unit file
- denial of service caused by a configuration that the administrator wrote
- reports from automated scanners without a demonstrated impact, social engineering and physical attacks

## Release integrity

Pre-releases are published on GitHub, on `ghcr.io` and on npm. The release workflow publishes each archive with a SHA-256 file and does not sign anything, so the checksum would detect a corrupted download but would not prove who published the file.

## Response targets

These are targets, not promises. Sysora is a small project and response times can slip.

| Step | Target |
| --- | --- |
| Acknowledge the report | 5 business days |
| Confirm or decline the report and rate its severity | 10 business days |
| Fix or mitigate a confirmed issue | 90 days, sooner for severe issues |

We will keep you informed while we work on it, credit you in the advisory unless you prefer not to be named, and publish the advisory once a fix is available. We ask you to keep the details private until then, and for at most 90 days after the report. If a fix needs more time we will say so and agree on a date with you.

## Safe harbor

We consider research done in good faith and within this policy to be authorized, and we will not pursue or support legal action against it. Good faith means:

- you test only against systems you own or have permission to test
- you access only the data needed to show the problem, and you do not modify, delete or share data that is not yours
- you do not degrade the service of others, and you do not use social engineering
- you report promptly and keep the details private until the advisory is published

This is a statement of intent by the maintainers, not a contract. It covers this project only: it does not authorize testing of GitHub, container registries, cloud providers or any other third party, and it does not bind them.
