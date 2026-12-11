use std::fmt;

use serde::{Deserialize, Serialize};

use crate::Sources;

const CGROUP_MARKERS: [(&str, ContainerRuntime); 8] = [
    ("crio", ContainerRuntime::Crio),
    ("cri-o", ContainerRuntime::Crio),
    ("cri-containerd", ContainerRuntime::Containerd),
    ("containerd", ContainerRuntime::Containerd),
    ("docker", ContainerRuntime::Docker),
    ("libpod", ContainerRuntime::Podman),
    ("lxc", ContainerRuntime::Lxc),
    ("kubepods", ContainerRuntime::Containerd),
];

const CGROUP_FILES: [&str; 2] = ["1/cgroup", "self/cgroup"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContainerRuntime {
    #[default]
    None,
    Docker,
    Podman,
    Containerd,
    Crio,
    Lxc,
    Other,
}

impl ContainerRuntime {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Docker => "docker",
            Self::Podman => "podman",
            Self::Containerd => "containerd",
            Self::Crio => "crio",
            Self::Lxc => "lxc",
            Self::Other => "other",
        }
    }
}

impl fmt::Display for ContainerRuntime {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

pub(crate) fn detect(sources: &Sources) -> ContainerRuntime {
    from_environment(sources)
        .or_else(|| from_marker_files(sources))
        .or_else(|| from_cgroups(sources))
        .unwrap_or(ContainerRuntime::None)
}

fn from_environment(sources: &Sources) -> Option<ContainerRuntime> {
    let runtime = match sources.env("container")? {
        "podman" => ContainerRuntime::Podman,
        "lxc" | "lxc-libvirt" => ContainerRuntime::Lxc,
        "docker" => ContainerRuntime::Docker,
        _ => ContainerRuntime::Other,
    };
    Some(runtime)
}

fn from_marker_files(sources: &Sources) -> Option<ContainerRuntime> {
    if sources.host_exists("/run/.containerenv") {
        Some(ContainerRuntime::Podman)
    } else if sources.host_exists("/.dockerenv") {
        Some(ContainerRuntime::Docker)
    } else {
        None
    }
}

fn from_cgroups(sources: &Sources) -> Option<ContainerRuntime> {
    CGROUP_FILES
        .iter()
        .filter_map(|relative| sources.read_proc(relative))
        .find_map(|text| classify(&text))
}

fn classify(cgroup_text: &str) -> Option<ContainerRuntime> {
    CGROUP_MARKERS
        .iter()
        .find(|(marker, _)| cgroup_text.contains(*marker))
        .map(|(_, runtime)| *runtime)
}

#[cfg(test)]
mod tests {
    use super::{ContainerRuntime, classify, detect};
    use crate::testing::FakeHost;

    fn runtime_of(host: &FakeHost) -> ContainerRuntime {
        detect(&host.sources())
    }

    #[test]
    fn a_plain_host_has_no_container_runtime() {
        assert_eq!(runtime_of(&FakeHost::new()), ContainerRuntime::None);
        let host = FakeHost::new().proc("1/cgroup", "0::/init.scope\n");
        assert_eq!(runtime_of(&host), ContainerRuntime::None);
    }

    #[test]
    fn the_container_variable_follows_the_systemd_convention() {
        for (value, expected) in [
            ("podman", ContainerRuntime::Podman),
            ("lxc", ContainerRuntime::Lxc),
            ("lxc-libvirt", ContainerRuntime::Lxc),
            ("docker", ContainerRuntime::Docker),
            ("systemd-nspawn", ContainerRuntime::Other),
        ] {
            let host = FakeHost::new().env("container", value);
            assert_eq!(runtime_of(&host), expected, "{value}");
        }
    }

    #[test]
    fn marker_files_identify_podman_and_docker() {
        let docker = FakeHost::new().host_file("/.dockerenv", "");
        assert_eq!(runtime_of(&docker), ContainerRuntime::Docker);
        let podman = FakeHost::new().host_file("/run/.containerenv", "");
        assert_eq!(runtime_of(&podman), ContainerRuntime::Podman);
    }

    #[test]
    fn the_podman_marker_beats_the_docker_marker() {
        let host = FakeHost::new().host_file("/.dockerenv", "").host_file("/run/.containerenv", "");
        assert_eq!(runtime_of(&host), ContainerRuntime::Podman);
    }

    #[test]
    fn cgroup_text_identifies_each_runtime() {
        for (text, expected) in [
            ("0::/system.slice/docker-abc.scope", ContainerRuntime::Docker),
            ("0::/docker/abc", ContainerRuntime::Docker),
            ("0::/machine.slice/libpod-abc.scope", ContainerRuntime::Podman),
            ("0::/lxc.payload.web/", ContainerRuntime::Lxc),
            ("0::/system.slice/containerd.service", ContainerRuntime::Containerd),
            ("0::/kubepods/burstable/pod1/abc", ContainerRuntime::Containerd),
            (
                "0::/kubepods.slice/kubepods-pod1.slice/cri-containerd-abc.scope",
                ContainerRuntime::Containerd,
            ),
        ] {
            assert_eq!(classify(text), Some(expected), "{text}");
        }
    }

    #[test]
    fn a_cri_o_pod_is_not_mistaken_for_containerd() {
        let text = "0::/kubepods.slice/kubepods-burstable.slice/kubepods-burstable-pod1.slice/crio-abc.scope";
        assert_eq!(classify(text), Some(ContainerRuntime::Crio));
        assert_eq!(classify("0::/kubepods.slice/cri-o-abc.scope"), Some(ContainerRuntime::Crio));
    }

    #[test]
    fn docker_under_kubernetes_is_reported_as_docker() {
        let text = "0::/kubepods.slice/kubepods-pod1.slice/docker-abc.scope";
        assert_eq!(classify(text), Some(ContainerRuntime::Docker));
    }

    #[test]
    fn cgroup_files_are_read_from_pid_one_then_from_self() {
        let from_init = FakeHost::new().proc("1/cgroup", "0::/docker/abc\n");
        assert_eq!(runtime_of(&from_init), ContainerRuntime::Docker);
        let from_self = FakeHost::new().proc("self/cgroup", "0::/docker/abc\n");
        assert_eq!(runtime_of(&from_self), ContainerRuntime::Docker);
    }

    #[test]
    fn host_pid_namespaces_still_find_the_agents_own_cgroup() {
        let host = FakeHost::new()
            .proc("1/cgroup", "0::/init.scope\n")
            .proc("self/cgroup", "0::/kubepods.slice/cri-containerd-abc.scope\n");
        assert_eq!(runtime_of(&host), ContainerRuntime::Containerd);
    }

    #[test]
    fn explicit_evidence_beats_cgroup_text() {
        let host = FakeHost::new()
            .env("container", "podman")
            .host_file("/.dockerenv", "")
            .proc("1/cgroup", "0::/kubepods.slice/crio-abc.scope\n");
        assert_eq!(runtime_of(&host), ContainerRuntime::Podman);
        let files = FakeHost::new()
            .host_file("/.dockerenv", "")
            .proc("1/cgroup", "0::/kubepods.slice/crio-abc.scope\n");
        assert_eq!(runtime_of(&files), ContainerRuntime::Docker);
    }

    #[test]
    fn as_str_matches_the_serialized_name() {
        for variant in [
            ContainerRuntime::None,
            ContainerRuntime::Docker,
            ContainerRuntime::Podman,
            ContainerRuntime::Containerd,
            ContainerRuntime::Crio,
            ContainerRuntime::Lxc,
            ContainerRuntime::Other,
        ] {
            let serialized = serde_json::to_string(&variant).unwrap();
            assert_eq!(serialized, format!("\"{}\"", variant.as_str()));
            assert_eq!(variant.to_string(), variant.as_str());
        }
    }
}
