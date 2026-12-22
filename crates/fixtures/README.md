# sysora-fixtures

Test support for the crates that read a host. Nothing in the agent depends on it at run time.

- `FakeHost` is a temporary directory laid out like a host: `proc/`, `sys/` and any other path, reachable through `HostPaths`. Writing the same content twice leaves the file untouched, so a scenario that rewrites a few hundred files per round only pays for what changed. Symbolic links may dangle, which is how `/proc/<pid>/fd/<n>` entries such as `socket:[123]` look on a real host.
- `Rng` is a small seeded generator (`SplitMix64`) so a generated host is reproducible from one number.
- The statistics helpers compute bootstrap intervals, paired differences and Wilson intervals for the experiment reports.

```rust
use sysora_fixtures::{FakeHost, Rng};

let mut host = FakeHost::new().unwrap();
host.write("proc/meminfo", "MemTotal: 2048 kB\n").unwrap();
host.link("proc/7/fd/3", "socket:[4242]").unwrap();

let paths = host.paths();
assert!(std::fs::read_to_string(paths.proc_path("meminfo")).unwrap().starts_with("MemTotal"));
assert_eq!(std::fs::read_link(paths.proc_path("7/fd/3")).unwrap().to_str(), Some("socket:[4242]"));

let mut rng = Rng::new(42);
assert_eq!(Rng::new(42).next_u64(), rng.next_u64());
```
