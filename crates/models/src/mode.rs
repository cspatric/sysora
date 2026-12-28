use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Active,
    Shadow,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Shadow => "shadow",
        }
    }

    pub fn is_shadow(self) -> bool {
        self == Self::Shadow
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::Mode;

    #[test]
    fn models_are_active_unless_the_pack_says_otherwise() {
        assert_eq!(Mode::default(), Mode::Active);
        assert!(!Mode::Active.is_shadow());
        assert!(Mode::Shadow.is_shadow());
        assert_eq!(Mode::Shadow.to_string(), "shadow");
    }

    #[test]
    fn parses_from_text() {
        #[derive(serde::Deserialize)]
        struct Holder {
            mode: Mode,
        }
        let holder: Holder = toml::from_str("mode = \"shadow\"").unwrap();
        assert_eq!(holder.mode, Mode::Shadow);
        assert!(toml::from_str::<Holder>("mode = \"loud\"").is_err());
    }
}
