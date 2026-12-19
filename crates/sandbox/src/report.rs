use serde::Serialize;

use crate::tier::{Backend, State, Tier};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BackendStatus {
    pub backend: Backend,
    pub tier: Tier,
    pub state: State,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Report {
    pub architecture: String,
    pub backends: Vec<BackendStatus>,
    pub cgroup: State,
    pub notes: Vec<String>,
}

impl Report {
    pub fn status(&self, backend: Backend) -> Option<&BackendStatus> {
        self.backends.iter().find(|status| status.backend == backend)
    }

    pub fn is_available(&self, backend: Backend) -> bool {
        self.status(backend).is_some_and(|status| status.state.is_available())
    }

    pub fn best_tier(&self) -> Option<Tier> {
        self.backends
            .iter()
            .filter(|status| status.state.is_available())
            .map(|status| status.tier)
            .max()
    }

    pub fn describe_best(&self) -> String {
        self.best_tier().map_or_else(|| "none".to_owned(), |tier| tier.label().to_owned())
    }

    pub fn select(&self, required: Tier, forced: Option<Backend>) -> Option<Backend> {
        const ORDER: [Backend; 5] = [
            Backend::MicroVm,
            Backend::NativeNamespaces,
            Backend::Bubblewrap,
            Backend::Container,
            Backend::NativeProcess,
        ];
        let usable = |backend: Backend| self.is_available(backend) && backend.tier() >= required;
        match forced {
            Some(backend) => usable(backend).then_some(backend),
            None => ORDER.into_iter().find(|backend| usable(*backend)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BackendStatus, Report};
    use crate::tier::{Backend, State, Tier};

    fn report(available: &[Backend]) -> Report {
        Report {
            architecture: "test".to_owned(),
            backends: Backend::ALL
                .into_iter()
                .map(|backend| BackendStatus {
                    backend,
                    tier: backend.tier(),
                    state: if available.contains(&backend) {
                        State::Available("yes".to_owned())
                    } else {
                        State::Unavailable("no".to_owned())
                    },
                })
                .collect(),
            cgroup: State::Unavailable("no".to_owned()),
            notes: Vec::new(),
        }
    }

    #[test]
    fn selection_never_returns_a_weaker_tier_than_required() {
        let weak = report(&[Backend::NativeProcess]);
        assert_eq!(weak.best_tier(), Some(Tier::Process));
        assert_eq!(weak.select(Tier::Namespace, None), None);
        assert_eq!(weak.select(Tier::Process, None), Some(Backend::NativeProcess));
        let strong =
            report(&[Backend::NativeProcess, Backend::Bubblewrap, Backend::NativeNamespaces]);
        assert_eq!(strong.select(Tier::Namespace, None), Some(Backend::NativeNamespaces));
        assert_eq!(
            strong.select(Tier::Namespace, Some(Backend::Bubblewrap)),
            Some(Backend::Bubblewrap)
        );
        assert_eq!(strong.select(Tier::Namespace, Some(Backend::NativeProcess)), None);
        assert_eq!(strong.select(Tier::MicroVm, None), None);
        assert_eq!(report(&[]).best_tier(), None);
    }
}
