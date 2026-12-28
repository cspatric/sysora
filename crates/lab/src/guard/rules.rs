use super::observe::HostState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    ContainerRuntime,
    ServiceCount,
    PublicListeners,
    HighLoad,
    LowMemory,
}

impl Rule {
    pub const ALL: [Self; 5] = [
        Self::ContainerRuntime,
        Self::ServiceCount,
        Self::PublicListeners,
        Self::HighLoad,
        Self::LowMemory,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::ContainerRuntime => "container-runtime",
            Self::ServiceCount => "service-count",
            Self::PublicListeners => "public-listeners",
            Self::HighLoad => "high-load",
            Self::LowMemory => "low-memory",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|rule| rule.name() == name)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Thresholds {
    pub max_containers: usize,
    pub max_services: usize,
    pub max_public_listeners: usize,
    pub max_load_per_cpu: f64,
    pub min_available_mib: u64,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            max_containers: 0,
            max_services: 60,
            max_public_listeners: 3,
            max_load_per_cpu: 0.5,
            min_available_mib: 2048,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Observation {
    pub rule: Rule,
    pub tripped: bool,
    pub detail: String,
}

pub fn evaluate(state: &HostState, limits: &Thresholds) -> Vec<Observation> {
    let mut observations = Vec::new();
    observations.push(Observation {
        rule: Rule::ContainerRuntime,
        tripped: state.running_containers > limits.max_containers,
        detail: format!(
            "{} running container scopes, at most {} allowed",
            state.running_containers, limits.max_containers
        ),
    });
    observations.push(Observation {
        rule: Rule::ServiceCount,
        tripped: state.running_services > limits.max_services,
        detail: format!(
            "{} running system services, at most {} allowed",
            state.running_services, limits.max_services
        ),
    });
    observations.push(Observation {
        rule: Rule::PublicListeners,
        tripped: state.public_listeners > limits.max_public_listeners,
        detail: format!(
            "{} TCP ports listen beyond loopback, at most {} allowed",
            state.public_listeners, limits.max_public_listeners
        ),
    });
    let (load_tripped, load_detail) = match state.load_one {
        Some(load) if state.cpus > 0 => {
            let per_cpu = load / f64::from(u32::try_from(state.cpus).unwrap_or(u32::MAX));
            (
                per_cpu > limits.max_load_per_cpu,
                format!(
                    "load average {load:.2} on {} cpus is {per_cpu:.2} per cpu, at most {:.2} allowed",
                    state.cpus, limits.max_load_per_cpu
                ),
            )
        }
        _ => (true, "the load average or the number of cpus cannot be read".to_owned()),
    };
    observations.push(Observation {
        rule: Rule::HighLoad,
        tripped: load_tripped,
        detail: load_detail,
    });
    let available_mib = state.memory_available_kib.map(|kib| kib / 1024);
    let floor = match state.memory_total_kib {
        Some(total) => limits.min_available_mib.max(total / 1024 / 10),
        None => limits.min_available_mib,
    };
    observations.push(Observation {
        rule: Rule::LowMemory,
        tripped: available_mib.is_none_or(|available| available < floor),
        detail: match available_mib {
            Some(available) => format!("{available} MiB available, at least {floor} MiB needed"),
            None => "the available memory cannot be read".to_owned(),
        },
    });
    observations
}
