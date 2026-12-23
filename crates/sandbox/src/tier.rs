use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Process,
    Namespace,
    MicroVm,
}

impl Tier {
    pub fn label(self) -> &'static str {
        match self {
            Self::Process => "process",
            Self::Namespace => "namespace",
            Self::MicroVm => "microvm",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Process, Self::Namespace, Self::MicroVm]
            .into_iter()
            .find(|tier| tier.label() == text)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backend {
    NativeNamespaces,
    Bubblewrap,
    NativeProcess,
    Container,
    MicroVm,
}

impl Backend {
    pub const ALL: [Self; 5] = [
        Self::NativeNamespaces,
        Self::Bubblewrap,
        Self::NativeProcess,
        Self::Container,
        Self::MicroVm,
    ];

    pub fn tier(self) -> Tier {
        match self {
            Self::NativeProcess => Tier::Process,
            Self::NativeNamespaces | Self::Bubblewrap | Self::Container => Tier::Namespace,
            Self::MicroVm => Tier::MicroVm,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::NativeNamespaces => "native-namespaces",
            Self::Bubblewrap => "bubblewrap",
            Self::NativeProcess => "native-process",
            Self::Container => "container",
            Self::MicroVm => "microvm",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|backend| backend.label() == text)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "detail", rename_all = "snake_case")]
pub enum State {
    Available(String),
    Unavailable(String),
}

impl State {
    pub fn is_available(&self) -> bool {
        matches!(self, Self::Available(_))
    }
}

#[cfg(test)]
mod tests {
    use super::{Backend, Tier};

    #[test]
    fn tiers_are_ordered_and_names_round_trip() {
        assert!(Tier::Process < Tier::Namespace && Tier::Namespace < Tier::MicroVm);
        for backend in Backend::ALL {
            assert_eq!(Backend::parse(backend.label()), Some(backend));
        }
        assert_eq!(Tier::parse("namespace"), Some(Tier::Namespace));
        assert_eq!(Tier::parse("other"), None);
        assert_eq!(Backend::Bubblewrap.tier(), Tier::Namespace);
        assert_eq!(Backend::NativeProcess.tier(), Tier::Process);
    }
}
