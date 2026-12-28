# sysora-audit

A tamper-evident audit trail for everything the agent does on its own. Entries are appended to a hash-chained log, each one carries a keyed tag, and the log is split into segments that stay verifiable as a single chain. The crate has no dependency on the harness, the policy engine or any provider: components hand it typed events and it stores them.

```rust
use sysora_audit::{Actor, AuditConfig, Event, VerifyOptions, Writer, verify};
use sysora_telemetry::Timestamp;

let base = tempfile::tempdir()?;
let dir = base.path().join("audit");
let at = Timestamp::from_unix_millis(1_700_000_000_000);

let (mut writer, verification_key) =
    Writer::initialize(&dir, &AuditConfig::default(), at, &Actor::system("example"))?;
let receipt = writer.append(
    at,
    &Actor::agent("agent-1"),
    &Event::StateChanged {
        session: "s1".to_owned(),
        from: "planning".to_owned(),
        to: "acting".to_owned(),
        reason: "the plan was accepted".to_owned(),
    },
)?;
drop(writer);

let report = verify(&dir, &verification_key, &VerifyOptions::default())?;
assert!(report.is_verified());
assert_eq!(report.last_seq, Some(receipt.seq));
# Ok::<(), Box<dyn std::error::Error>>(())
```

## How the chain works

Each entry is one JSON line, `{"entry":{...},"mac":"<hex>"}`, in a file named `segment-NNNNNN.jsonl`.

- The `entry` object holds `schema`, `chain` (a random identifier of this log), `segment`, `seq` (starts at 0 and never repeats), `at` (milliseconds since the Unix epoch, supplied by the caller), `prev` (the tag of the previous entry, all zeros for the first), `actor` and `event`.
- The tag of entry `n` is `HMAC-SHA256(K_n, 0x01 || u32_be(len(chain)) || chain || entry_bytes)`, computed over the exact bytes of the `entry` object as written. The verifier checks the line byte for byte against the form the writer produces, so a change to any byte of a line, including the whitespace around the tag, is a break.
- The key moves forward after every entry: `K_(n+1) = HMAC-SHA256(K_n, 0x02)`. The old key is overwritten, so a key stolen from the host cannot re-sign entries that were written before the theft.
- `prev` links every entry to its predecessor, so an attacker who does hold the key at some position must rewrite every later entry as well.

## Key custody

`Writer::initialize` creates the chain and returns the root key `K_0` once. The caller keeps it off the audited host (a vault, another machine, a printed card). The host keeps only the evolving key in `chain.state` (mode 0600, replaced atomically), which can sign what comes next and verify nothing that came before.

What an attacker with file access can and cannot do:

| Attacker holds | Edit or delete an old entry | Append a forged entry | Cut the end of the log | Start over with a new chain |
| --- | --- | --- | --- | --- |
| Write access to the segments only | Detected (tag, link, sequence) | Detected at the next verification, and the writer refuses to continue | Detected by the head file, by the writer's state, or by an anchor | Detected by an anchor or by the wrong key |
| Also the `chain.state` file | Detected | Possible from the sequence number in the state onward, impossible before it | Detected by an anchor only, once the head file is rewritten to match | Detected by an anchor or by the wrong key |
| The root key `K_0` | Possible: whoever holds it can rewrite history | Possible | Possible | Possible |

Three limits follow from the construction and are not hidden:

- Removing the oldest entries or segments cannot be told apart from retention. `VerifyOptions::require_genesis` turns it into a break for logs that are never pruned, and the report says when it accepted a log that does not start at sequence 0.
- Cutting the end of the log is caught only by comparing against something the attacker could not rewrite: the sequence and tag the operator noted earlier (`VerifyOptions::expect_head`, the "anchor"), or the writer's own state at its next start. The head file inside the directory helps against accidents, not against an attacker who also rewrites it.
- The tag is symmetric. The key that verifies the log can also forge it, so it must not live on the audited host.

A key is referenced as `file:/absolute/path` or `credential:NAME` (a systemd credential below `$CREDENTIALS_DIRECTORY`), never as an environment variable and never inline. The file must be a regular file owned by the current user or by root, with no group or other permission bits, and it is opened without following symbolic links and checked on the open descriptor.

## Files

| File | Mode | Content |
| --- | --- | --- |
| `segment-NNNNNN.jsonl` | 0640 | Entries. A segment rotates after it reaches `segment_bytes` (default 4 MiB), so it can exceed that by at most one entry. |
| `head.json` | 0640 | Chain, segment, sequence and tag of the last entry. Public. |
| `chain.state` | 0600 | Chain identifier, next sequence, last tag and the evolving key. Secret. |
| `chain.lock` | 0600 | Held with `flock` for the lifetime of the writer, so there is one writer per chain. |

The directory is created with mode 0750, and the writer refuses a directory that group or others can write to, or that belongs to someone other than the current user or root.

## Crash safety

The order of every append is: write the line, `fsync` it, write `head.json`, replace `chain.state` and `fsync` it. A crash can leave a partial last line, a log one entry ahead of the state, or a log several entries ahead of an old state restored from a backup. `Writer::open` handles each case:

- A partial last line is cut off. The next `append` first records `chain_recovered` with the number of bytes discarded, so the repair is part of the trail.
- A state one entry behind is advanced only after the last entry's tag verifies under the state's key. A state further behind, up to `MAX_REPLAY_ENTRIES`, is advanced only after every entry after it verifies.
- A log shorter than the state, a state that is missing or belongs to another chain, or an entry the state key does not vouch for makes `open` fail with an error instead of continuing.
- A failed write poisons the writer, which refuses further appends until the chain is opened again. An `append` that returns an error may or may not have reached the log, so callers treat it as unknown.

`SyncMode::Always` (the default) pays for three `fsync` calls per entry. `SyncMode::Never` exists for tests and for throwaway logs.

## What is recorded

Every entry carries the actor (kind `operator`, `agent` or `system`, and an identifier), the time and the event. The events of schema version 1:

| `kind` | Fields besides the actor and the time |
| --- | --- |
| `chain_started` | `created_by` |
| `chain_recovered` | `discarded_bytes`, `replayed_entries` |
| `policy_loaded` | `policy` (digest of the file), `outcome`, `rules`, `reason` |
| `session_started` | `session`, `role`, `task` (digest), `tool_catalog` (digest), `policy`, `grant`, `ceiling`, `budget` |
| `state_changed` | `session`, `from`, `to`, `reason` |
| `model_requested`, `model_responded`, `model_failed` | `session`, `step`, digests of the request and the response, token counts, the stop reason or a redacted excerpt of the error |
| `tool_requested` | `session`, `step`, `call`, `tool`, `risk`, `arguments` (digest), `argument_names`, `weakest_provenance`, `grant` |
| `policy_decided` | `session`, `call`, `tool`, `decision`, `rule`, `reason`, `policy` |
| `approval_requested`, `approval_resolved` | `session`, `call`, `approval`, `action` (digest of the exact action), `expires_at` or `outcome` and `approver` |
| `tool_executed` | `session`, `call`, `tool`, `outcome`, `result` (digest), `evidence` (references), `duration_ms`, a redacted `excerpt` |
| `verification` | `session`, `verdict`, `checks` |
| `escalated`, `session_finished` | `session`, the reason or the final state, step, tool call and token totals |
| `action_authorized`, `action_planned`, `action_applied`, `action_verified`, `action_rolled_back`, `action_refused` | `action`, `hash` (digest of the exact action), the decision, the rule and the policy, or the verification and rollback outcome |

What never reaches the log: arguments and results as such (only their digests and the names of the arguments), secrets, and raw content from untrusted sources. The only free text is an `Excerpt`: the input is flattened to one line, scrubbed of private key blocks, `key=value` pairs whose key looks sensitive, `Authorization` credentials, URL user information and well-known token shapes, and only then cut to at most 256 bytes. The scrubbing is a heuristic, not a guarantee. A secret in a shape it does not know can survive, which is why excerpts are short and why the digest, not the text, identifies what was exchanged.

Readers ignore fields they do not know, and the verifier refuses entries with a schema newer than it understands (`schema_too_new`) instead of guessing.

## Verifying

`verify` reads the segments in order with memory bounded by one line (longer than 96 KiB is a break) and stops at the first break, reporting its kind, segment, line and sequence:

| Kind | Meaning |
| --- | --- |
| `empty`, `empty_segment`, `missing_segment`, `truncated_segment` | No entries, an empty segment followed by another, a gap in the segment numbers, a partial line inside a segment that is followed by another |
| `oversized`, `malformed`, `schema_too_new` | A line that cannot be an entry |
| `chain_mismatch`, `segment_mismatch` | An entry from another chain, or in a segment other than the one it records |
| `sequence_gap`, `sequence_regress`, `previous_mismatch` | Entries removed, repeated or reordered, or a link that does not match |
| `tag_mismatch` | The entry was changed, or was not written with this key |
| `genesis_missing` | `require_genesis` was set and the log does not start at 0 |
| `head_mismatch`, `anchor_mismatch` | The log contradicts the head file or the anchor |
| `advance_too_long` | The first entry is more than `max_advance` (20 million) key steps from the root key |

Warnings do not fail verification: a partial last line as after a crash, an empty last segment, a log that starts after sequence 0, a missing or lagging head file, and files that look like segments but are not named like them.

`read_entries` lists entries without a key and without verifying them, for display. Its result says `verified: false`.

## Bounds

| Item | Bound |
| --- | --- |
| One entry | 64 KiB, larger entries are refused before anything is written |
| One free-text excerpt | 256 bytes, scanning at most 16 KiB of input |
| Memory while verifying or showing | One line (96 KiB) plus the last `N` entries shown (at most 1000) |
| Disk | `retain_segments` (default 64) times about `segment_bytes` (default 4 MiB), or unbounded when retention is switched off |
| Crash replay when opening | `MAX_REPLAY_ENTRIES` (1 million) |
