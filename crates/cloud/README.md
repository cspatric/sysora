# sysora-cloud

Offline detection of where a Sysora agent runs: cloud provider, orchestrator, container runtime and virtualization.

The detector reads local files and a snapshot of the process environment. It never opens a socket, never calls a cloud metadata service and never starts a subprocess, so it works on an air-gapped host and costs microseconds. Every probe that fails is reported as "unknown", never as an error.

The result becomes resource labels that are attached to findings and incidents, so an alert says which node, pod and cloud it came from without adding a label to every sample.

```rust
use sysora_cloud::{Environment, Orchestrator, Sources};
use sysora_host::HostPaths;

let variables = [
    ("KUBERNETES_SERVICE_HOST", "10.96.0.1"),
    ("NODE_NAME", "ip-10-0-0-5"),
    ("POD_NAME", "web-1"),
    ("POD_NAMESPACE", "shop"),
]
.map(|(key, value)| (key.to_owned(), value.to_owned()));

let sources = Sources::new(HostPaths::under("/nonexistent/sysora"), variables);
let environment = Environment::detect(&sources);

assert_eq!(environment.orchestrator, Orchestrator::Kubernetes);
assert_eq!(environment.pod.as_deref(), Some("web-1"));
assert_eq!(environment.labels().get("k8s.namespace"), Some("shop"));
assert!(environment.is_containerized());
```

## What it looks at

| Question | Evidence, in order |
| --- | --- |
| Orchestrator | `KUBERNETES_SERVICE_HOST`; `ECS_CONTAINER_METADATA_URI_V4`, `ECS_CONTAINER_METADATA_URI` or an `AWS_EXECUTION_ENV` naming ECS; `K_SERVICE` with `K_REVISION`; `NOMAD_ALLOC_ID`. Kubernetes wins when several match. |
| Container runtime | the `container` variable; `/run/.containerenv`; `/.dockerenv`; runtime names in `/proc/1/cgroup` and `/proc/self/cgroup`. Explicit evidence beats cgroup text. A Kubernetes pod with no other evidence is reported as `containerd`. |
| Virtualization | the `hypervisor` flag of the first `flags` line in `/proc/cpuinfo`. Architectures without a `flags` line (ARM) are reported as unknown. |
| Cloud provider | DMI files under `/sys/class/dmi/id` (vendor, product, asset tags) and `/sys/hypervisor/uuid`; only when DMI identifies nothing, environment hints such as `AWS_EXECUTION_ENV`, `K_SERVICE` or `CONTAINER_APP_NAME`. |
| Kubernetes identity | `NODE_NAME`, `POD_NAME`, `POD_NAMESPACE`; the pod falls back to the hostname and the namespace to the service account file under the host root. |
| Hostname | `/proc/sys/kernel/hostname`, then `HOSTNAME`. |

Environment hints are weaker than DMI: `AWS_REGION` or `K_SERVICE` can be set on hosts that are not in that cloud. DMI always wins when it identifies a provider.

Supported providers: AWS, Google Cloud, Azure, Oracle Cloud, Hetzner, Alibaba Cloud, Vultr, `DigitalOcean` and `OpenStack`.

## What it does not do

- It does not call the instance metadata service of any cloud, so it cannot report the region, zone or instance type. The AWS instance id is read from the DMI board asset tag when the platform exposes it.
- It does not talk to the Kubernetes API. Pod, node and namespace come from the environment, so expose them with the downward API:

```yaml
env:
  - name: NODE_NAME
    valueFrom: { fieldRef: { fieldPath: spec.nodeName } }
  - name: POD_NAME
    valueFrom: { fieldRef: { fieldPath: metadata.name } }
  - name: POD_NAMESPACE
    valueFrom: { fieldRef: { fieldPath: metadata.namespace } }
```

- It does not inspect other processes or containers on the node.

## Resource labels

`Environment::labels` returns only the labels whose value is known.

| Label | Values | Present when |
| --- | --- | --- |
| `cloud.provider` | `aws`, `gcp`, `azure`, `oracle`, `digitalocean`, `hetzner`, `alibaba`, `vultr`, `openstack` | a provider is identified |
| `cloud.instance_id` | EC2 instance id | AWS exposes it in DMI |
| `orchestrator` | `kubernetes`, `ecs`, `cloud_run`, `nomad` | an orchestrator is detected |
| `container.runtime` | `docker`, `podman`, `containerd`, `crio`, `lxc`, `other` | a container runtime is detected |
| `host.name` | the node name, else the hostname | either is known |
| `k8s.namespace` | namespace of the pod | Kubernetes and the namespace is known |
| `k8s.pod` | pod name | Kubernetes and the pod is known |
| `virtualization` | `virtual`, `bare_metal` | it can be determined |

## Testing against a fake host

`Sources` takes the paths and the environment explicitly, so tests and tools can describe any host without touching the real one. `Sources::from_process` snapshots the real environment. Its `Debug` output prints only the number of variables, never their values.
