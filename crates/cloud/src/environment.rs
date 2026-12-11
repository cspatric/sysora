use std::borrow::Cow;

use serde::{Deserialize, Serialize};
use sysora_telemetry::Labels;

use crate::orchestrator::{self, Workload};
use crate::{ContainerRuntime, Orchestrator, Provider, Sources, Virtualization};
use crate::{container, provider, virtualization};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Environment {
    pub provider: Provider,
    pub orchestrator: Orchestrator,
    pub container: ContainerRuntime,
    pub virtualization: Virtualization,
    pub hostname: Option<String>,
    pub node: Option<String>,
    pub namespace: Option<String>,
    pub pod: Option<String>,
    pub instance_id: Option<String>,
}

impl Environment {
    pub fn detect(sources: &Sources) -> Self {
        let orchestrator = orchestrator::detect(sources);
        let hostname = detect_hostname(sources);
        let container = match container::detect(sources) {
            ContainerRuntime::None if orchestrator == Orchestrator::Kubernetes => {
                ContainerRuntime::Containerd
            }
            detected => detected,
        };
        let workload = if orchestrator == Orchestrator::Kubernetes {
            orchestrator::kubernetes_workload(sources, hostname.as_deref())
        } else {
            Workload::default()
        };
        let cloud = provider::detect(sources);
        Self {
            provider: cloud.provider,
            orchestrator,
            container,
            virtualization: virtualization::detect(sources),
            hostname,
            node: workload.node,
            namespace: workload.namespace,
            pod: workload.pod,
            instance_id: cloud.instance_id,
        }
    }

    pub fn is_containerized(&self) -> bool {
        self.container != ContainerRuntime::None || self.orchestrator != Orchestrator::None
    }

    pub fn labels(&self) -> Labels {
        let fixed = [
            (
                "cloud.provider",
                (self.provider != Provider::Unknown).then_some(self.provider.as_str()),
            ),
            (
                "orchestrator",
                (self.orchestrator != Orchestrator::None).then_some(self.orchestrator.as_str()),
            ),
            (
                "container.runtime",
                (self.container != ContainerRuntime::None).then_some(self.container.as_str()),
            ),
            (
                "virtualization",
                (self.virtualization != Virtualization::Unknown)
                    .then_some(self.virtualization.as_str()),
            ),
        ];
        let named = [
            ("cloud.instance_id", self.instance_id.clone()),
            ("host.name", self.node.clone().or_else(|| self.hostname.clone())),
            ("k8s.namespace", self.namespace.clone()),
            ("k8s.pod", self.pod.clone()),
        ];
        let borrowed = fixed.into_iter().filter_map(|(key, value)| {
            value.map(|value| (key, Cow::<'static, str>::Borrowed(value)))
        });
        let owned = named
            .into_iter()
            .filter_map(|(key, value)| value.map(|value| (key, Cow::<'static, str>::Owned(value))));
        Labels::from_pairs(borrowed.chain(owned))
    }

    pub fn summary(&self) -> String {
        let mut parts = vec![self.machine_summary()];
        parts.extend(self.workload_summary());
        parts.join(", ")
    }

    fn machine_summary(&self) -> String {
        let kind = match self.virtualization {
            Virtualization::Virtual => "virtual machine",
            Virtualization::BareMetal => "bare metal host",
            Virtualization::Unknown => "host",
        };
        let provider = self.provider;
        if provider == Provider::Unknown { kind.to_owned() } else { format!("{provider} {kind}") }
    }

    fn workload_summary(&self) -> Option<String> {
        match self.orchestrator {
            Orchestrator::None => self.standalone_container_summary(),
            Orchestrator::Kubernetes => Some(self.with_runtime(self.kubernetes_summary())),
            Orchestrator::Ecs => Some(self.with_runtime("ecs task".to_owned())),
            Orchestrator::CloudRun => Some(self.with_runtime("cloud run service".to_owned())),
            Orchestrator::Nomad => Some(self.with_runtime("nomad allocation".to_owned())),
        }
    }

    fn kubernetes_summary(&self) -> String {
        let mut words = vec!["kubernetes pod".to_owned()];
        words.extend(self.pod.clone());
        words.extend(self.namespace.as_ref().map(|namespace| format!("in namespace {namespace}")));
        words.extend(self.node.as_ref().map(|node| format!("on node {node}")));
        words.join(" ")
    }

    fn with_runtime(&self, workload: String) -> String {
        match self.container {
            ContainerRuntime::None | ContainerRuntime::Other => workload,
            runtime => format!("{workload} ({runtime})"),
        }
    }

    fn standalone_container_summary(&self) -> Option<String> {
        match self.container {
            ContainerRuntime::None => None,
            ContainerRuntime::Other => Some("container".to_owned()),
            runtime => Some(format!("{runtime} container")),
        }
    }
}

fn detect_hostname(sources: &Sources) -> Option<String> {
    sources.read_proc("sys/kernel/hostname").or_else(|| sources.env("HOSTNAME").map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use sysora_host::HostPaths;

    use super::Environment;
    use crate::testing::{FakeHost, METAL_CPUINFO, VM_CPUINFO};
    use crate::{ContainerRuntime, Orchestrator, Provider, Sources, Virtualization};

    const SERVICE_ACCOUNT: &str = "/var/run/secrets/kubernetes.io/serviceaccount/namespace";

    fn detect(host: &FakeHost) -> Environment {
        Environment::detect(&host.sources())
    }

    #[test]
    fn a_bare_metal_host_has_no_cloud_or_container_markers() {
        let host = FakeHost::new()
            .proc("cpuinfo", METAL_CPUINFO)
            .proc("sys/kernel/hostname", "db-01\n")
            .proc("1/cgroup", "0::/init.scope\n");
        let environment = detect(&host);
        assert_eq!(environment.provider, Provider::Unknown);
        assert_eq!(environment.orchestrator, Orchestrator::None);
        assert_eq!(environment.container, ContainerRuntime::None);
        assert_eq!(environment.virtualization, Virtualization::BareMetal);
        assert_eq!(environment.hostname.as_deref(), Some("db-01"));
        assert!(!environment.is_containerized());
    }

    #[test]
    fn an_aws_nitro_vm_reports_its_instance_id() {
        let host = FakeHost::new()
            .proc("cpuinfo", VM_CPUINFO)
            .dmi("sys_vendor", "Amazon EC2")
            .dmi("board_asset_tag", "i-0123456789abcdef0");
        let environment = detect(&host);
        assert_eq!(environment.provider, Provider::Aws);
        assert_eq!(environment.virtualization, Virtualization::Virtual);
        assert_eq!(environment.instance_id.as_deref(), Some("i-0123456789abcdef0"));
    }

    #[test]
    fn a_gcp_vm_is_recognized() {
        let host = FakeHost::new()
            .proc("cpuinfo", VM_CPUINFO)
            .dmi("product_name", "Google Compute Engine");
        let environment = detect(&host);
        assert_eq!(environment.provider, Provider::Gcp);
        assert_eq!(environment.instance_id, None);
    }

    #[test]
    fn an_azure_vm_is_recognized() {
        let host = FakeHost::new()
            .proc("cpuinfo", VM_CPUINFO)
            .dmi("chassis_asset_tag", "7783-7084-3265-9085-8269-3286-77");
        assert_eq!(detect(&host).provider, Provider::Azure);
    }

    #[test]
    fn a_kubernetes_pod_on_containerd_collects_its_identity() {
        let host = FakeHost::new()
            .proc("cpuinfo", VM_CPUINFO)
            .dmi("sys_vendor", "Amazon EC2")
            .env("KUBERNETES_SERVICE_HOST", "10.96.0.1")
            .env("NODE_NAME", "ip-10-0-0-5")
            .env("POD_NAME", "web-1")
            .host_file(SERVICE_ACCOUNT, "shop\n")
            .proc(
                "1/cgroup",
                "0::/kubepods.slice/kubepods-burstable.slice/kubepods-burstable-pod1.slice/cri-containerd-abc.scope\n",
            );
        let environment = detect(&host);
        assert_eq!(environment.provider, Provider::Aws);
        assert_eq!(environment.orchestrator, Orchestrator::Kubernetes);
        assert_eq!(environment.container, ContainerRuntime::Containerd);
        assert_eq!(environment.node.as_deref(), Some("ip-10-0-0-5"));
        assert_eq!(environment.pod.as_deref(), Some("web-1"));
        assert_eq!(environment.namespace.as_deref(), Some("shop"));
        assert!(environment.is_containerized());
    }

    #[test]
    fn a_kubernetes_pod_without_runtime_evidence_defaults_to_containerd() {
        let host = FakeHost::new().env("KUBERNETES_SERVICE_HOST", "10.96.0.1");
        assert_eq!(detect(&host).container, ContainerRuntime::Containerd);
    }

    #[test]
    fn a_kubernetes_pod_keeps_the_runtime_it_can_prove() {
        let host = FakeHost::new()
            .env("KUBERNETES_SERVICE_HOST", "10.96.0.1")
            .proc("1/cgroup", "0::/kubepods.slice/kubepods-pod1.slice/crio-abc.scope\n");
        assert_eq!(detect(&host).container, ContainerRuntime::Crio);
    }

    #[test]
    fn the_pod_name_falls_back_to_the_hostname() {
        let host = FakeHost::new()
            .env("KUBERNETES_SERVICE_HOST", "10.96.0.1")
            .proc("sys/kernel/hostname", "web-7d9f\n");
        assert_eq!(detect(&host).pod.as_deref(), Some("web-7d9f"));
    }

    #[test]
    fn workload_fields_stay_empty_outside_kubernetes() {
        let host = FakeHost::new()
            .env("NODE_NAME", "node-1")
            .env("POD_NAME", "web-1")
            .env("POD_NAMESPACE", "shop")
            .env("NOMAD_ALLOC_ID", "5f2a");
        let environment = detect(&host);
        assert_eq!(environment.orchestrator, Orchestrator::Nomad);
        assert_eq!((environment.node, environment.pod, environment.namespace), (None, None, None));
    }

    #[test]
    fn a_docker_container_is_recognized() {
        let host = FakeHost::new().host_file("/.dockerenv", "");
        let environment = detect(&host);
        assert_eq!(environment.container, ContainerRuntime::Docker);
        assert_eq!(environment.orchestrator, Orchestrator::None);
        assert!(environment.is_containerized());
    }

    #[test]
    fn an_ecs_task_is_recognized() {
        let host = FakeHost::new()
            .env("ECS_CONTAINER_METADATA_URI_V4", "http://169.254.170.2/v4/abc")
            .env("AWS_EXECUTION_ENV", "AWS_ECS_FARGATE");
        let environment = detect(&host);
        assert_eq!(environment.orchestrator, Orchestrator::Ecs);
        assert_eq!(environment.provider, Provider::Aws);
    }

    #[test]
    fn a_cloud_run_service_is_recognized() {
        let host = FakeHost::new().env("K_SERVICE", "api").env("K_REVISION", "api-001");
        let environment = detect(&host);
        assert_eq!(environment.orchestrator, Orchestrator::CloudRun);
        assert_eq!(environment.provider, Provider::Gcp);
    }

    #[test]
    fn a_nomad_allocation_is_recognized() {
        let host = FakeHost::new().env("NOMAD_ALLOC_ID", "5f2a");
        assert_eq!(detect(&host).orchestrator, Orchestrator::Nomad);
    }

    #[test]
    fn a_podman_container_is_recognized() {
        let host = FakeHost::new().host_file("/run/.containerenv", "");
        assert_eq!(detect(&host).container, ContainerRuntime::Podman);
    }

    #[test]
    fn kubernetes_beats_nomad() {
        let host = FakeHost::new()
            .env("NOMAD_ALLOC_ID", "5f2a")
            .env("KUBERNETES_SERVICE_HOST", "10.96.0.1");
        assert_eq!(detect(&host).orchestrator, Orchestrator::Kubernetes);
    }

    #[test]
    fn the_hostname_falls_back_to_the_environment() {
        let host = FakeHost::new().env("HOSTNAME", "from-env");
        assert_eq!(detect(&host).hostname.as_deref(), Some("from-env"));
        let both =
            FakeHost::new().env("HOSTNAME", "from-env").proc("sys/kernel/hostname", "from-proc");
        assert_eq!(detect(&both).hostname.as_deref(), Some("from-proc"));
    }

    #[test]
    fn unreadable_sources_give_an_empty_environment() {
        let sources = Sources::new(HostPaths::under("/nonexistent/sysora-cloud-test"), []);
        let environment = Environment::detect(&sources);
        assert_eq!(environment, Environment::default());
        assert!(environment.labels().is_empty());
        assert!(!environment.is_containerized());
    }

    #[test]
    fn labels_carry_only_known_values() {
        let host = FakeHost::new()
            .proc("cpuinfo", VM_CPUINFO)
            .dmi("sys_vendor", "Amazon EC2")
            .dmi("board_asset_tag", "i-0123456789abcdef0")
            .env("KUBERNETES_SERVICE_HOST", "10.96.0.1")
            .env("NODE_NAME", "ip-10-0-0-5")
            .env("POD_NAME", "web-1")
            .env("POD_NAMESPACE", "shop")
            .proc("sys/kernel/hostname", "web-1\n");
        let labels = detect(&host).labels();
        assert_eq!(labels.get("cloud.provider"), Some("aws"));
        assert_eq!(labels.get("cloud.instance_id"), Some("i-0123456789abcdef0"));
        assert_eq!(labels.get("orchestrator"), Some("kubernetes"));
        assert_eq!(labels.get("container.runtime"), Some("containerd"));
        assert_eq!(labels.get("host.name"), Some("ip-10-0-0-5"));
        assert_eq!(labels.get("k8s.namespace"), Some("shop"));
        assert_eq!(labels.get("k8s.pod"), Some("web-1"));
        assert_eq!(labels.get("virtualization"), Some("virtual"));
        assert_eq!(labels.len(), 8);
    }

    #[test]
    fn labels_omit_unknown_values() {
        let host = FakeHost::new().proc("cpuinfo", METAL_CPUINFO);
        let labels = detect(&host).labels();
        assert_eq!(labels.len(), 1);
        assert_eq!(labels.get("virtualization"), Some("bare_metal"));
        assert_eq!(labels.get("cloud.provider"), None);
        assert_eq!(labels.get("orchestrator"), None);
        assert_eq!(labels.get("container.runtime"), None);
    }

    #[test]
    fn the_host_name_label_uses_the_hostname_without_a_node() {
        let host = FakeHost::new().proc("sys/kernel/hostname", "db-01\n");
        assert_eq!(detect(&host).labels().get("host.name"), Some("db-01"));
    }

    fn environment(provider: Provider, virtualization: Virtualization) -> Environment {
        Environment { provider, virtualization, ..Environment::default() }
    }

    #[test]
    fn the_summary_describes_the_machine() {
        assert_eq!(Environment::default().summary(), "host");
        let metal = environment(Provider::Unknown, Virtualization::BareMetal);
        assert_eq!(metal.summary(), "bare metal host");
        let vm = environment(Provider::Gcp, Virtualization::Virtual);
        assert_eq!(vm.summary(), "gcp virtual machine");
        let unknown_kind = environment(Provider::Hetzner, Virtualization::Unknown);
        assert_eq!(unknown_kind.summary(), "hetzner host");
    }

    #[test]
    fn the_summary_describes_a_kubernetes_pod() {
        let pod = Environment {
            orchestrator: Orchestrator::Kubernetes,
            container: ContainerRuntime::Containerd,
            pod: Some("web-1".to_owned()),
            node: Some("ip-10-0-0-5".to_owned()),
            ..environment(Provider::Aws, Virtualization::Virtual)
        };
        assert_eq!(
            pod.summary(),
            "aws virtual machine, kubernetes pod web-1 on node ip-10-0-0-5 (containerd)"
        );
        let with_namespace = Environment { namespace: Some("shop".to_owned()), ..pod };
        assert_eq!(
            with_namespace.summary(),
            "aws virtual machine, kubernetes pod web-1 in namespace shop on node ip-10-0-0-5 (containerd)"
        );
    }

    #[test]
    fn the_summary_describes_other_workloads() {
        let docker = Environment {
            container: ContainerRuntime::Docker,
            ..environment(Provider::Gcp, Virtualization::Virtual)
        };
        assert_eq!(docker.summary(), "gcp virtual machine, docker container");
        let other = Environment { container: ContainerRuntime::Other, ..Environment::default() };
        assert_eq!(other.summary(), "host, container");
        let ecs = Environment {
            orchestrator: Orchestrator::Ecs,
            container: ContainerRuntime::Docker,
            ..Environment::default()
        };
        assert_eq!(ecs.summary(), "host, ecs task (docker)");
        let nomad = Environment { orchestrator: Orchestrator::Nomad, ..Environment::default() };
        assert_eq!(nomad.summary(), "host, nomad allocation");
        let cloud_run =
            Environment { orchestrator: Orchestrator::CloudRun, ..Environment::default() };
        assert_eq!(cloud_run.summary(), "host, cloud run service");
    }

    #[test]
    fn a_kubernetes_pod_without_a_name_is_still_described() {
        let pod = Environment { orchestrator: Orchestrator::Kubernetes, ..Environment::default() };
        assert_eq!(pod.summary(), "host, kubernetes pod");
    }

    #[test]
    fn the_environment_survives_a_serde_round_trip() {
        let host = FakeHost::new()
            .proc("cpuinfo", VM_CPUINFO)
            .dmi("sys_vendor", "Amazon EC2")
            .dmi("board_asset_tag", "i-0123456789abcdef0")
            .env("KUBERNETES_SERVICE_HOST", "10.96.0.1")
            .env("POD_NAME", "web-1");
        let original = detect(&host);
        let json = serde_json::to_string(&original).unwrap();
        let restored: Environment = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, original);
        assert!(json.contains("\"provider\":\"aws\""));
        assert!(json.contains("\"orchestrator\":\"kubernetes\""));
    }

    #[test]
    fn missing_fields_deserialize_to_their_defaults() {
        let restored: Environment = serde_json::from_str(r#"{"provider":"gcp"}"#).unwrap();
        assert_eq!(restored.provider, Provider::Gcp);
        assert_eq!(restored.orchestrator, Orchestrator::None);
        assert_eq!(restored.virtualization, Virtualization::Unknown);
    }

    #[test]
    fn detecting_the_real_host_never_panics() {
        let sources = Sources::from_process(HostPaths::system());
        let environment = Environment::detect(&sources);
        assert_ne!(environment.summary(), "");
        let _ = environment.labels();
    }
}
