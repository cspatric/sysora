use std::fmt;

use serde::{Deserialize, Serialize};

use crate::Sources;

const SERVICE_ACCOUNT_NAMESPACE: &str = "/var/run/secrets/kubernetes.io/serviceaccount/namespace";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Orchestrator {
    #[default]
    None,
    Kubernetes,
    Ecs,
    Nomad,
    CloudRun,
}

impl Orchestrator {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Kubernetes => "kubernetes",
            Self::Ecs => "ecs",
            Self::Nomad => "nomad",
            Self::CloudRun => "cloud_run",
        }
    }
}

impl fmt::Display for Orchestrator {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Workload {
    pub(crate) node: Option<String>,
    pub(crate) namespace: Option<String>,
    pub(crate) pod: Option<String>,
}

pub(crate) fn detect(sources: &Sources) -> Orchestrator {
    if sources.has_env("KUBERNETES_SERVICE_HOST") {
        Orchestrator::Kubernetes
    } else if is_ecs(sources) {
        Orchestrator::Ecs
    } else if sources.has_env("K_SERVICE") && sources.has_env("K_REVISION") {
        Orchestrator::CloudRun
    } else if sources.has_env("NOMAD_ALLOC_ID") {
        Orchestrator::Nomad
    } else {
        Orchestrator::None
    }
}

pub(crate) fn kubernetes_workload(sources: &Sources, hostname: Option<&str>) -> Workload {
    Workload {
        node: sources.env("NODE_NAME").map(str::to_owned),
        namespace: sources
            .env("POD_NAMESPACE")
            .map(str::to_owned)
            .or_else(|| sources.read_host(SERVICE_ACCOUNT_NAMESPACE)),
        pod: sources.env("POD_NAME").or(hostname).map(str::to_owned),
    }
}

fn is_ecs(sources: &Sources) -> bool {
    sources.has_env("ECS_CONTAINER_METADATA_URI_V4")
        || sources.has_env("ECS_CONTAINER_METADATA_URI")
        || sources.env("AWS_EXECUTION_ENV").is_some_and(|value| value.contains("ECS"))
}

#[cfg(test)]
mod tests {
    use super::{Orchestrator, Workload, detect, kubernetes_workload};
    use crate::testing::FakeHost;

    fn orchestrator_of(host: &FakeHost) -> Orchestrator {
        detect(&host.sources())
    }

    #[test]
    fn no_markers_mean_no_orchestrator() {
        assert_eq!(orchestrator_of(&FakeHost::new()), Orchestrator::None);
    }

    #[test]
    fn kubernetes_is_recognized_by_the_service_host() {
        let host = FakeHost::new().env("KUBERNETES_SERVICE_HOST", "10.96.0.1");
        assert_eq!(orchestrator_of(&host), Orchestrator::Kubernetes);
    }

    #[test]
    fn ecs_is_recognized_by_its_metadata_variables() {
        for (key, value) in [
            ("ECS_CONTAINER_METADATA_URI_V4", "http://169.254.170.2/v4/abc"),
            ("ECS_CONTAINER_METADATA_URI", "http://169.254.170.2/v3/abc"),
            ("AWS_EXECUTION_ENV", "AWS_ECS_FARGATE"),
        ] {
            let host = FakeHost::new().env(key, value);
            assert_eq!(orchestrator_of(&host), Orchestrator::Ecs, "{key}");
        }
    }

    #[test]
    fn a_lambda_execution_environment_is_not_ecs() {
        let host = FakeHost::new().env("AWS_EXECUTION_ENV", "AWS_Lambda_nodejs20.x");
        assert_eq!(orchestrator_of(&host), Orchestrator::None);
    }

    #[test]
    fn cloud_run_needs_both_service_and_revision() {
        let both = FakeHost::new().env("K_SERVICE", "api").env("K_REVISION", "api-001");
        assert_eq!(orchestrator_of(&both), Orchestrator::CloudRun);
        let service_only = FakeHost::new().env("K_SERVICE", "api");
        assert_eq!(orchestrator_of(&service_only), Orchestrator::None);
    }

    #[test]
    fn nomad_is_recognized_by_the_allocation_id() {
        let host = FakeHost::new().env("NOMAD_ALLOC_ID", "5f2a");
        assert_eq!(orchestrator_of(&host), Orchestrator::Nomad);
    }

    #[test]
    fn kubernetes_wins_when_several_orchestrators_match() {
        let host = FakeHost::new()
            .env("NOMAD_ALLOC_ID", "5f2a")
            .env("ECS_CONTAINER_METADATA_URI_V4", "http://169.254.170.2/v4/abc")
            .env("KUBERNETES_SERVICE_HOST", "10.96.0.1");
        assert_eq!(orchestrator_of(&host), Orchestrator::Kubernetes);
    }

    #[test]
    fn empty_variables_do_not_count() {
        let host = FakeHost::new().env("KUBERNETES_SERVICE_HOST", "");
        assert_eq!(orchestrator_of(&host), Orchestrator::None);
    }

    #[test]
    fn the_workload_comes_from_the_downward_api_variables() {
        let host = FakeHost::new()
            .env("NODE_NAME", "ip-10-0-0-5")
            .env("POD_NAME", "web-1")
            .env("POD_NAMESPACE", "shop");
        let workload = kubernetes_workload(&host.sources(), Some("ignored"));
        assert_eq!(
            workload,
            Workload {
                node: Some("ip-10-0-0-5".to_owned()),
                namespace: Some("shop".to_owned()),
                pod: Some("web-1".to_owned()),
            }
        );
    }

    #[test]
    fn the_pod_falls_back_to_the_hostname_and_the_namespace_to_the_service_account() {
        let host = FakeHost::new()
            .host_file("/var/run/secrets/kubernetes.io/serviceaccount/namespace", "shop\n");
        let workload = kubernetes_workload(&host.sources(), Some("web-7d9f"));
        assert_eq!(workload.pod.as_deref(), Some("web-7d9f"));
        assert_eq!(workload.namespace.as_deref(), Some("shop"));
        assert_eq!(workload.node, None);
    }

    #[test]
    fn the_namespace_variable_beats_the_service_account_file() {
        let host = FakeHost::new()
            .env("POD_NAMESPACE", "from-env")
            .host_file("/var/run/secrets/kubernetes.io/serviceaccount/namespace", "from-file");
        let workload = kubernetes_workload(&host.sources(), None);
        assert_eq!(workload.namespace.as_deref(), Some("from-env"));
    }

    #[test]
    fn nothing_known_gives_an_empty_workload() {
        let workload = kubernetes_workload(&FakeHost::new().sources(), None);
        assert_eq!(workload, Workload::default());
    }

    #[test]
    fn as_str_matches_the_serialized_name() {
        for variant in [
            Orchestrator::None,
            Orchestrator::Kubernetes,
            Orchestrator::Ecs,
            Orchestrator::Nomad,
            Orchestrator::CloudRun,
        ] {
            let serialized = serde_json::to_string(&variant).unwrap();
            assert_eq!(serialized, format!("\"{}\"", variant.as_str()));
            assert_eq!(variant.to_string(), variant.as_str());
        }
    }
}
