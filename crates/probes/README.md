# sysora-probes

Typed, read-only probes of a Linux host. A probe answers one narrow question about one process, one cgroup or the host, from files that the kernel exposes, and it says how it got the answer.

Every probe has a `ProbeSpec`: a name, a cost class (`C0` to `C3`), a risk class (`ReadOnly` or `ReadOnlySensitive`), a time budget (at most 250 ms) and a bound on the size of its output. There is no risk class for a probe that changes anything, and the crate has no write path: all file access goes through `HostFs`, whose operations are listed in `ALLOWED_OPERATIONS` and recorded, and a test scans the source for anything else.

Every result is a `ProbeResult` with a state, a value and a provenance:

| State | Meaning |
| --- | --- |
| `observed` | The files were read and the value is complete. |
| `denied` | The kernel refused the read. The agent does not retry with more privilege. |
| `absent` | The file or the process does not exist, or could not be read for another reason, which the notes give. |
| `raced` | The process that the request names ended or was replaced while the probe ran. The value is not used. |
| `truncated` | The output or the time budget cut the value. What is there is true and incomplete. |

Arguments name entities, never paths or free text: a process is a pid with its start time, a cgroup is a relative path without `..`, a log is an index into the list of configured sources. Files and logs are untrusted input. Their content is bounded, decoded lossily, stripped of control characters and never executed.

```text
Request ──▶ Runner ──▶ HostFs (read, list, readlink, stat, tail) ──▶ ProbeResult
```

## Limits

- Probes read the files of the host as they are at that moment. Two probes of one investigation can see different moments.
- `stack` needs privilege on most kernels and then reports `denied`. `smaps_rollup` walks the page tables of the process and can take milliseconds on a large one, which is why it has cost class `C3` and the time budget decides how much of it is read.
- `socket_owners` and `top_entities` look at many processes and stop at fixed counts, and say `truncated` when they stop.
- Disk space comes from `statvfs` through the `UsageSource` trait, so tests can supply it.
