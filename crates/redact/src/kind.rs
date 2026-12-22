use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    PrivateKey,
    CloudKey,
    ServiceToken,
    Jwt,
    Bearer,
    BasicAuth,
    UrlCredentials,
    SecretField,
    HighEntropy,
    IpAddress,
    Email,
}

impl Kind {
    pub const ALL: [Self; 11] = [
        Self::PrivateKey,
        Self::CloudKey,
        Self::ServiceToken,
        Self::Jwt,
        Self::Bearer,
        Self::BasicAuth,
        Self::UrlCredentials,
        Self::SecretField,
        Self::HighEntropy,
        Self::IpAddress,
        Self::Email,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::PrivateKey => "private_key",
            Self::CloudKey => "cloud_key",
            Self::ServiceToken => "service_token",
            Self::Jwt => "jwt",
            Self::Bearer => "bearer",
            Self::BasicAuth => "basic_auth",
            Self::UrlCredentials => "url_credentials",
            Self::SecretField => "secret_field",
            Self::HighEntropy => "high_entropy",
            Self::IpAddress => "ip_address",
            Self::Email => "email",
        }
    }

    pub const fn mask(self) -> &'static str {
        match self {
            Self::PrivateKey => "[REDACTED:private_key]",
            Self::CloudKey => "[REDACTED:cloud_key]",
            Self::ServiceToken => "[REDACTED:service_token]",
            Self::Jwt => "[REDACTED:jwt]",
            Self::Bearer => "[REDACTED:bearer]",
            Self::BasicAuth => "[REDACTED:basic_auth]",
            Self::UrlCredentials => "[REDACTED:url_credentials]",
            Self::SecretField => "[REDACTED:secret_field]",
            Self::HighEntropy => "[REDACTED:high_entropy]",
            Self::IpAddress => "[REDACTED:ip_address]",
            Self::Email => "[REDACTED:email]",
        }
    }
}

pub const MASK_PREFIX: &str = "[REDACTED:";

pub const LONGEST_MASK: usize = 26;

#[cfg(test)]
mod tests {
    use super::{Kind, LONGEST_MASK, MASK_PREFIX};

    #[test]
    fn every_mask_names_its_kind() {
        for kind in Kind::ALL {
            assert_eq!(kind.mask(), format!("{MASK_PREFIX}{}]", kind.name()));
        }
    }

    #[test]
    fn the_longest_mask_constant_is_exact() {
        let longest = Kind::ALL.iter().map(|kind| kind.mask().len()).max().unwrap_or(0);
        assert_eq!(longest, LONGEST_MASK);
    }

    #[test]
    fn names_are_unique_and_serialize_the_same_way() {
        let mut names: Vec<&str> = Kind::ALL.iter().map(|kind| kind.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), Kind::ALL.len());
        for kind in Kind::ALL {
            let json = serde_json::to_string(&kind).unwrap();
            assert_eq!(json, format!("\"{}\"", kind.name()));
        }
    }

    #[test]
    fn declaration_order_is_the_priority_order() {
        assert!(Kind::PrivateKey < Kind::SecretField);
        assert!(Kind::SecretField < Kind::HighEntropy);
        assert!(Kind::HighEntropy < Kind::Email);
    }
}
