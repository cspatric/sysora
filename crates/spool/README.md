# sysora-spool

A bounded, restart-safe, on-disk queue. The Sysora uplink keeps every record in it until the Hub acknowledges the record, so a partition or a Hub outage never makes the agent stall or grow without limit.

## Guarantees

- **Hard bounds.** The directory never holds more than `max_bytes` bytes or `max_records` pending records. Both limits are checked before every append and are tested against the real size of the directory.
- **Oldest first.** When a limit would be exceeded, the oldest segment is deleted, never the newest data. The loss granularity is one segment, at most a quarter of the configured capacity. Every lost record and byte is counted in `dropped_records` and `dropped_bytes`, and the counters survive restarts.
- **At least once.** `peek` returns records in append order without removing them. Only `commit_through` removes records, and committing is idempotent. A crash between a successful send and the commit sends the records again; the receiver removes duplicates.
- **Restart safe.** Appended records are written to the segment file by `flush` (and by `peek`, `commit_through` and drop). A restart finds them again. The spool does not call `fsync`, so a power loss can lose the most recent unsynced records.
- **Damage tolerant.** Every record carries a CRC-32. A torn or damaged frame is cut off, the intact records before it are kept, and the records known to be lost are counted in `corrupt_records`. A damaged length field can never cause an allocation larger than the segment file.
- **One owner.** A non-blocking exclusive lock on `lock` makes a second `Spool::open` of the same directory fail with `SpoolError::Locked`.
- **Private.** The directory is created with mode 0700 and every file with mode 0600.

## Layout

```text
<dir>/lock                   advisory lock, empty
<dir>/state                  head id, next id, drop and damage counters, CRC protected
<dir>/seg-<first id>.log     segment: "SYSPOOL1", first id, then frames
frame                        length u32, CRC-32 u32, at_ms u64, payload (all little endian)
```

## Configuration

| Field | Default | Meaning |
|---|---|---|
| `max_bytes` | 32 MiB | Bytes on disk, including headers; must be at least 4 times `segment_bytes` |
| `max_records` | 100000 | Pending records; at least 4 |
| `segment_bytes` | 1 MiB | Rotation size of one segment file |
| `max_record_bytes` | 256 KiB | Largest accepted payload; larger payloads are refused with `TooLarge` |

## Use

```text
let mut spool = Spool::open(SpoolConfig::new("/var/lib/sysora/spool"))?;
let id = spool.append(now_ms, payload)?;
let batch = spool.peek(256, 1 << 20)?;
spool.commit_through(batch.last().map(|entry| entry.id).unwrap_or(0))?;
```

`peek` always returns at least one record when any is pending, even if that record is larger than `max_bytes`.

The type is single threaded by design: the uplink worker thread owns it, and the agent thread never touches the disk.
