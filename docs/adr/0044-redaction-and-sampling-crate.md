# 0044. Redaction, fingerprinting and sampling in their own crate

- **Status:** Accepted
- **Date:** 2026-12-18
- **Deciders:** Sysora maintainers

## Context

Findings, incidents and log text can carry secrets: a token in a command line, a password in a URL, a private key in a log line. Records go to sinks and to the status file, and later components will send them off the host. The agent must not publish a secret that it can recognise, and it must not let a noisy source fill the sinks. The same engine has to serve the agent, the command line and the components that do not exist yet, and it must have a stated bound for every input.

## Decision

We will put redaction, log fingerprints, adaptive sampling and the egress policy in one crate, `sysora-redact`, that depends only on `sysora-telemetry`, and the agent calls it at one place before a record leaves.

- **Hand written linear scanners, no regular expression engine.** The detectors are prefix, shape and key name matchers over bytes. A third-party engine would add a dependency, and its worst case on hostile input is the thing we are bounding. Input over 1 MiB is truncated with a marker, the output is at most 8 times the input plus 64 bytes, at most 4 passes run, and a private key block is masked for at most 16 KiB.
- **Masks name the kind**, `[REDACTED:<kind>]`, and the engine is deterministic and idempotent, so a masked record can be masked again with no change.
- **On by default** for secrets, off for IP addresses and e-mail addresses, because masking those removes information that operators need. High entropy detection is on and its known false positives are documented.
- **Fingerprints** reduce a line to a template of numbers, addresses, timestamps, identifiers and hashes, with a hash of its first 8 bytes, a bounded number of templates and a counted overflow.
- **Sampling** is per source with a window and a budget, drops are counted, incidents are never sampled, and it is off by default.
- **Egress policy** is a library type that components ask before they send. It decides and the caller obeys, so a component that does not ask is not stopped by it, and the documents say so.
- The agent applies the engine in `Agent::records` after sampling and before the publisher, and to the open incidents of the status file. The status file shows counts and never the masked text.
- `sysora redact` runs the same engine on standard input.

## Alternatives considered

- **Regular expressions.** Easier to write and to extend. A backtracking engine has a quadratic or exponential worst case on hostile input, and even a linear one adds a dependency to the trust base. The one quadratic case that the hand written matcher had was found by the adversarial tests and fixed.
- **Redaction in each sink.** Each sink would need the same code, and a sink added later could forget it. One place before the publisher cannot be bypassed by a sink.
- **Redaction at collection.** The collectors read kernel files that hold counters, not text, and the observers are where free text enters.
- **Mask by dropping the record.** It loses the incident the record reports. Masking the value keeps the record and its meaning.

## Consequences

- **Positive:** secrets of the 22 generated kinds are masked before a sink or the status file sees them, with a measured recall of 100 percent for 18 of them and at least 99.6 percent for the rest, 0 of 40,000 generated ordinary and identifier heavy lines changed, and 46.3 MiB/s on one thread. The cost of a record is a bounded scan.
- **Negative:** the corpus is synthetic and was written by the authors of the detectors, so the figures are an upper bound for real logs. A bare hexadecimal string of 32 or 64 characters and a password with no key name around it are not detected, and long base62 identifiers, base64 data URIs and multipart boundaries can be masked by mistake. Redaction lowers the chance that a secret leaves the host and does not prove that none does.
- **Follow-ups:** measure on real logs, with permission, and add the kinds that are missing. Make the Hub, notifications and providers call `EgressPolicy` before they send. **Verify** the entropy settings on real data.
