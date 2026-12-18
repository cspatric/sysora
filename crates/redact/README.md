# sysora-redact

Secret redaction, log fingerprinting, adaptive sampling and an egress policy for everything that leaves the agent.

The crate has no network code, reads no file, starts no thread and contains no `unsafe`. Every function is deterministic: the same text and the same settings give the same output. Detection is hand written single-pass scanning over bytes, not a regular expression engine, so the time spent grows linearly with the input.

- `Redactor` masks secrets in a line or a whole text and reports what it masked, by kind and by count, never the secret.
- `LineRedactor` does the same one line at a time and remembers an open private key block between lines.
- `Fingerprinter` and `FingerprintBook` turn a log line into a stable template and hash, with a bounded number of templates and a counted overflow.
- `SamplingBoard` keeps a per source budget of accepted events per window and counts what it drops.
- `EgressPolicy` answers one question: may data go to this destination.
- `Redact` is the small trait that callers such as the Hub spool, notifications and provider egress take, so they do not depend on the engine.

```rust
use sysora_redact::{Kind, Redactor};

let redactor = Redactor::default();
let line = "pool exhausted for postgres://app:Tr0ub4dor3xyz@db.example.com/main";
let redacted = redactor.redact(line);

assert_eq!(
    redacted.text,
    "pool exhausted for postgres://app:[REDACTED:url_credentials]@db.example.com/main"
);
assert_eq!(redacted.report.count(Kind::UrlCredentials), 1);
assert!(!redacted.report.is_clean());
```

A text with nothing to mask comes back borrowed, without a copy, and with a clean report.

## What it masks

Every mask has the form `[REDACTED:<kind>]`, at most 26 bytes (`LONGEST_MASK`), so a reader can see what kind of value was removed and where.

| Kind | What it catches | On by default |
| --- | --- | --- |
| `private_key` | PEM private key blocks, from `-----BEGIN ... PRIVATE KEY-----` to the matching `END`; an unterminated block is masked to its 16 KiB window or to the end of the text | yes |
| `cloud_key` | AWS access key ids (`AKIA`, `ASIA`, `ABIA`, `ACCA`, `AGPA`, `AIDA`, `AIPA`, `ANPA`, `ANVA`, `AROA`), Google API keys (`AIza`), Google OAuth access tokens (`ya29.`) and client secrets (`GOCSPX-`) | yes |
| `service_token` | 46 vendor prefix rules, among them `github_pat_`, `ghp_` and `glpat-` (code hosting), `xoxb-`, `xapp-` and Slack webhook URLs, `sk_live_` and `whsec_` (payments), `npm_`, `pypi-`, `SG.`, `sk-ant-`, `sk-proj-` and `sk-`, `hf_`, `dop_v1_`, `shpat_`, `dckr_pat_`, `sq0atp-`, `hvs.`, `AGE-SECRET-KEY-1`, `ATATT3` and Discord webhook URLs | yes |
| `jwt` | Three part tokens whose first part starts with `eyJ`, the encoding of `{"` | yes |
| `bearer` | `Bearer <token>` | yes |
| `basic_auth` | `Basic <base64 credentials>` | yes |
| `url_credentials` | The password in `scheme://user:password@host`, and a bare long token used as the user | yes |
| `secret_field` | The value of a field whose name says it is secret, in `key=value`, `key: value`, JSON, YAML, query string, `--flag value` and connection string forms | yes |
| `high_entropy` | A long run of base64 or base64url characters that mixes lower case, upper case and a non letter, is not shaped like an identifier and has a Shannon entropy at or above `entropy_threshold` | yes (`high_entropy`) |
| `ip_address` | IPv4 and IPv6 addresses except loopback and unspecified ones, with or without a port | no (`mask_ip_addresses`) |
| `email` | `local@domain` addresses | no (`mask_emails`) |

Field names are compared after lower casing and dropping dashes, underscores, dots and spaces, so `API-Key`, `api_key` and `apiKey` are one name. A name is secret when it is one of `password`, `passwd`, `pwd`, `passphrase`, `secret`, `token`, `apikey`, `sessionid`, `credentials`, `creds`, `otp`, `dsn`, `connectionstring`, `bearer`, `jwt`, `cvv` and a few more, contains `password`, `apikey`, `privatekey`, `accesstoken`, `refreshtoken`, `clientsecret`, `secretaccesskey` and similar, ends in `secret`, `pwd`, `credentials`, `signature`, `signingkey`, `encryptionkey`, `masterkey` or `accesskey`, or ends in one of the names added with `extra_secret_keys`. For `authorization`, `proxy-authorization`, `cookie` and `set-cookie` the whole rest of the line is the value. The names `sig` and `sid`, and other names that end in `token`, only count when the value is not a plain number, because kernel audit lines carry `sig=11` and logs carry counts such as `max_token=512`.

A value that is clearly a reference, not a secret, is left alone: `$DB_PASSWORD`, `${DB_PASSWORD}`, `$(cat file)`, `%PASSWORD%`, `{{ password }}`, `env:NAME`, `file:/path`, `credential:name`, an existing `[REDACTED:...]` mask, an empty value, words such as `null`, `none`, `true`, `false`, `unset` or `required`, and runs of `*`, `x`, `#`, `.` or `-`.

Secrets that carry neither a known prefix nor a key name are the hard case. The entropy rule covers the ones that look random. It skips what is shaped like an identifier: hexadecimal ids, digests after a label such as `sha256:` or `md5:`, `sha512-` integrity strings, public keys, container ids, pod names, file paths and camel case type names.

## Settings

`PrivacySettings` is the `[privacy]` table. It rejects unknown keys, and `Redactor::new` and `validate` reject values out of range.

| Key | Default | Meaning |
| --- | --- | --- |
| `external_upload` | `false` | Data may go to a destination that is neither local nor listed |
| `redact_secrets` | `true` | Run the secret detectors |
| `mask_ip_addresses` | `false` | Mask public IP addresses |
| `mask_emails` | `false` | Mask e-mail addresses |
| `high_entropy` | `true` | Run the entropy rule |
| `entropy_min_length` | `28` | Shortest run the entropy rule looks at, 16 to 256 |
| `entropy_threshold` | `4.0` | Shannon entropy in bits per character, 2.0 to 6.0 |
| `extra_secret_keys` | `[]` | At most 64 more key names, each 2 to 64 letters, digits, dots, dashes, underscores or spaces |
| `allowed_destinations` | `[]` | At most 256 egress rules, see below |

The default entropy threshold comes from a sweep on the generated corpus: 3.4 to 4.0 give the same recall on bare 28 to 40 character secrets, 4.2 lets 1.25 percent of them through and 4.4 lets 11.9 percent through. Lower values did not catch more.

## Bounds

Every bound below has a test.

- **Input**: `MAX_INPUT_BYTES` is 1 MiB. A longer text is cut at the last whitespace in its final 4 KiB, the head is redacted, and the text ends with `[TRUNCATED:<n> bytes]`. `Report::truncated_bytes` says how much was dropped. A secret that straddles the cut is never kept partially. `Redactor::with_max_input` lowers or raises the cap.
- **Output**: at most `GROWTH_FACTOR` (8) times the input plus `GROWTH_SLACK` (64) bytes, because a mask can be longer than a short value.
- **Passes**: at most 4. A first pass that masks something is followed by passes until nothing more is found, because a mask can change which characters are adjacent.
- **Private key block**: 16 KiB. A stream that opens a block and never closes it stays masked for 16 KiB and then returns to normal.
- **Values**: quoted values up to 4096 bytes, unquoted values up to 512 bytes, `authorization` and cookie lines up to 4096 bytes.
- **Time**: linear in the input. 40 pathological inputs of 1 MiB each, among them long runs of one character, repeated `a://u:p@h/`, repeated `password=`, unterminated blocks and millions of `@` and `:`, must finish inside 20 seconds in a debug build, and each took at most 0.4 seconds when measured. One of them took 45 seconds before a quadratic lookup was fixed, which is why the test exists.
- **Memory**: the text, the list of spans and one output buffer.

The result is idempotent as long as the redacted form fits in the input cap: redacting the output again changes nothing. The property tests check this on 160,000 random texts, and the adversarial tests check it on the pathological inputs with the cap raised.

## Measured quality

The numbers come from `tests/corpus.rs`, which generates a labeled corpus from a fixed seed: 22 kinds of secrets in realistic surroundings, 34 templates of ordinary log lines and 12 templates of lines that are heavy in identifiers. Both the secrets and the log lines are synthetic and were written by the authors of the crate, so the numbers show that the detectors do what they were designed to do. They are not a claim about the logs of any real fleet. Run `cargo test -p sysora-redact --release --test corpus -- --ignored measure --nocapture` to reproduce them.

| Measure | Result |
| --- | --- |
| Recall, 1000 samples per kind, default settings | 100 percent for AWS access keys, keyed AWS secrets, GitHub, Slack, Stripe and Google tokens, JWTs, private keys, bearer tokens, URL passwords and the seven keyed forms |
| Recall, secrets with no prefix and no key name | 99.9 percent for a bare AWS secret key (1 of 1000 missed), 99.6 percent for base64 of 28 to 40 characters (4 missed), 100 percent for base64 of 41 to 64, 99.9 percent for base64url of 32 to 64 (1 missed) |
| Recall, Basic credentials | 99.6 percent (4 missed) |
| Ordinary log lines changed | 0 of 20,000 |
| Identifier heavy log lines changed | 0 of 20,000 |
| Throughput, default settings, one thread, release build | 46.3 MiB/s, 2.27 microseconds a line (200,000 ordinary lines, 22 MB) on the development machine |

The tests fail if recall drops below 99 percent for any kind, if a kind in the never missed list leaks once in 1000 samples, or if more than 0.5 percent of ordinary lines change.

Known gaps, each asserted by a test so that this text cannot drift from the behavior:

- A bare hexadecimal string of 32 or 64 characters is not masked without a key name or a prefix, because commit ids and digests look the same.
- A password with no key name around it is not masked.

Known false positives, also asserted: base64 data URIs, `multipart/form-data` boundaries and long base62 request ids are masked as `high_entropy`. Set `high_entropy = false` if that costs more than it protects.

Redaction lowers the chance that a secret leaves the host. It does not prove that none does.

## Streams

`LineRedactor` redacts one line at a time. A private key block spans many lines, so it keeps the state: from the `BEGIN` line to the `END` line every line becomes one `[REDACTED:private_key]` mask and the block counts once. Text after the `END` marker on the same line is scanned normally.

```rust
use sysora_redact::{LineRedactor, Redactor};

let redactor = Redactor::default();
let mut lines = LineRedactor::new(&redactor);
let output: Vec<String> = [
    "begin",
    "-----BEGIN PRIVATE KEY-----",
    "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7",
    "-----END PRIVATE KEY-----",
    "end",
]
.iter()
.map(|line| lines.redact_line(line).text.into_owned())
.collect();

assert_eq!(output[0], "begin");
assert!(output[1..4].iter().all(|line| line.starts_with("[REDACTED:private_key]")));
assert_eq!(output[4], "end");
assert!(!lines.in_private_key());
```

## Fields

`redact_field(key, value)` decides by the name first: a value under a secret key name is masked whatever it looks like, unless it is a reference as above. Use it for structured records, where the key is known. `is_sensitive_key` answers the same question without a value.

## The `Redact` trait

```rust
use std::borrow::Cow;

use sysora_redact::{Redact, Redactor, Report};

fn scrub<'a>(redactor: &dyn Redact, text: &'a str, report: &mut Report) -> Cow<'a, str> {
    redactor.redact(text, report)
}

let mut report = Report::default();
let text = scrub(&Redactor::default(), "retrying with password=hunter2hunter2", &mut report);

assert_eq!(text, "retrying with password=[REDACTED:secret_field]");
assert_eq!(report.total(), 1);
```

`Report` counts by kind and merges, so a caller that redacts many fields accumulates one report. It serializes to JSON without empty parts and holds counts, never text.

## Log fingerprints

A fingerprint groups log lines that say the same thing with different numbers. `Fingerprinter` redacts the line first, so a secret never reaches a template, then replaces the variable parts and collapses whitespace:

| Placeholder | Replaces |
| --- | --- |
| `<ts>` | `2026-12-18T10:00:00.123Z` and `2026-12-18 10:00:00+02:00` style timestamps |
| `<ip>` | IPv4 addresses |
| `<uuid>` | UUIDs |
| `<hex>` | Hexadecimal runs of 8 or more characters that contain a digit |
| `<tok>` | Alphanumeric runs of 20 or more characters that mix at least two of lower case, upper case and digits and contain a digit |
| `<n>` | Any other run of digits |

The hash is the first 8 bytes of SHA-256 over `sysora-fingerprint-v`, the version as a big endian `u32`, a zero byte and the template, written as 16 hexadecimal digits. `FINGERPRINT_VERSION` changes when the rules change, so stored hashes can be told apart.

```rust
use sysora_redact::{FingerprintBook, Fingerprinter, Observation, Redactor};

let fingerprinter = Fingerprinter::new(Redactor::default());
let first = fingerprinter.fingerprint("worker 17 retry 3 for 192.0.2.10 failed");
let second = fingerprinter.fingerprint("worker 4 retry 9 for 198.51.100.7 failed");

assert_eq!(first.template, "worker <n> retry <n> for <ip> failed");
assert_eq!(first.hash, second.hash);

let mut book = FingerprintBook::new(1024);
assert_eq!(book.observe(&first), Observation::New);
assert_eq!(book.observe(&second), Observation::Known);
assert_eq!(book.summary(10).top[0].count, 2);
```

Bounds: a line is cut at `DEFAULT_MAX_LINE_BYTES` (4096) before it is looked at, a template at `DEFAULT_MAX_TEMPLATE_BYTES` (256), and a `FingerprintBook` keeps at most `max_templates` templates (`DEFAULT_MAX_TEMPLATES`, 1024). Lines whose template does not fit are counted in `overflow_lines` and never stored, so a source that prints a new message every time cannot grow the book. `summary(top)` is ordered by count and then by hash, so it is deterministic.

## Adaptive sampling

A source that prints thousands of lines a second should not drown the rest. `SamplingBoard` keeps, for each source name, a window (10 seconds by default) and a budget of accepted events per window (1000 by default). Inside a window it accepts every N-th offered event, N starting at 1, and never more than the budget. When a window ends over budget, N for the next one becomes the number offered divided by the budget, rounded up and capped at `max_one_in`, so the accepted rate stays near the budget and the accepted events are spread over the window instead of being only the first ones. A window at or under half the budget halves N, and every idle window halves it again, so a quiet source returns to accepting everything. Every drop is counted per source, and `snapshot()` returns the counters that the status file shows.

The board holds at most `max_sources` names (64 by default, at most 1024), each clipped to 64 bytes. Further names share one `other` bucket and are counted in `diverted_to_other`. Sampling is off by default and `offer` accepts everything while it is off.

```rust
use std::time::Instant;

use sysora_redact::{Decision, SamplingBoard, SamplingSettings};

let settings = SamplingSettings { enabled: true, budget_per_window: 2, ..SamplingSettings::default() };
let mut board = SamplingBoard::new(settings).unwrap();
let now = Instant::now();

assert_eq!(board.offer("kmsg", now), Decision::Accept);
assert_eq!(board.offer("kmsg", now), Decision::Accept);
assert_eq!(board.offer("kmsg", now), Decision::Drop);

let state = &board.snapshot().sources[0];
assert_eq!((state.accepted, state.dropped), (2, 1));
```

`SharedSampling` wraps a board in an `Arc<Mutex<_>>` for several threads and recovers from a poisoned lock. Time is an argument, so tests never sleep. The board only decides: a source is sampled only if it calls `offer`.

## Egress policy

`EgressPolicy` is the single check a component runs before it sends data off the host. A destination is a URL or `host:port`. It is allowed when it is local (`localhost`, a loopback address, `unix:` or `file:`), when a listed rule matches, or when `external_upload` is true. Otherwise it is denied.

A rule is an exact host (`hub.example.com`), a suffix (`*.example.com`, which does not match `example.com` itself), an IP address or a CIDR range (`198.51.100.0/24`, `2001:db8::/32`), each with an optional `:port`. Host names compare in lower case, and the user information in a URL is ignored when matching.

```rust
use sysora_redact::{PrivacySettings, Reason, Verdict};

let settings = PrivacySettings {
    allowed_destinations: vec!["*.example.com".to_owned(), "198.51.100.0/24".to_owned()],
    ..PrivacySettings::default()
};
let policy = settings.egress().unwrap();

assert_eq!(policy.check_text("https://hub.example.com/v1/ingest").unwrap(), Verdict::Allowed(Reason::Listed));
assert_eq!(policy.check_text("http://198.51.100.20:8080/").unwrap(), Verdict::Allowed(Reason::Listed));
assert_eq!(policy.check_text("http://127.0.0.1:9000/").unwrap(), Verdict::Allowed(Reason::Local));
assert_eq!(policy.check_text("https://203.0.113.9/").unwrap(), Verdict::Denied);
```

The policy decides and the call site obeys. This crate cannot stop a component that does not ask.

## Tests

- Unit tests next to the code, including the boundaries of every detector and the placeholders it must leave alone.
- `tests/corpus.rs`: recall and precision on the generated corpus, with floors that fail the build.
- `tests/adversarial.rs`: 40 pathological inputs of 1 MiB with time and growth limits, a linear growth check, truncation at the cap and an endless private key.
- `tests/properties.rs`: seeded random text for determinism, idempotence and the growth bound; generated secrets never survive; line by line and whole text agree; streamed private keys never leak.

The generators live in `tests/support` and use a seeded `SplitMix64` generator, so every run produces the same corpus.
