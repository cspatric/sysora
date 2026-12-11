# sysora-host

`HostPaths` tells every Sysora component where the host's `/proc`, `/sys` and root directory live.

On a plain host the defaults are the real paths. In a container, mount the host directories somewhere else and point Sysora at them, so the agent observes the node instead of its own sandbox. The same type lets tests run against a fake directory tree.

```rust
use sysora_host::HostPaths;

let system = HostPaths::system();
assert_eq!(system.proc_path("meminfo").to_str(), Some("/proc/meminfo"));

let mounted = HostPaths::under("/host");
assert_eq!(mounted.proc_path("meminfo").to_str(), Some("/host/proc/meminfo"));
assert_eq!(mounted.host_path("/var/lib").to_str(), Some("/host/var/lib"));
assert_eq!(mounted.cgroup_root().to_str(), Some("/host/sys/fs/cgroup"));
```

## Configuration

```toml
root = "/host/root"
proc = "/host/proc"
sys = "/host/sys"
```

Every key is optional and defaults to the real path. Unknown keys are rejected.
