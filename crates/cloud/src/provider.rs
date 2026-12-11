use std::fmt;

use serde::{Deserialize, Serialize};

use crate::Sources;

const AZURE_CHASSIS_ASSET_TAG: &str = "7783-7084-3265-9085-8269-3286-77";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    Aws,
    Gcp,
    Azure,
    Oracle,
    #[serde(rename = "digitalocean")]
    DigitalOcean,
    Hetzner,
    Alibaba,
    Vultr,
    #[serde(rename = "openstack")]
    OpenStack,
    #[default]
    Unknown,
}

impl Provider {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Aws => "aws",
            Self::Gcp => "gcp",
            Self::Azure => "azure",
            Self::Oracle => "oracle",
            Self::DigitalOcean => "digitalocean",
            Self::Hetzner => "hetzner",
            Self::Alibaba => "alibaba",
            Self::Vultr => "vultr",
            Self::OpenStack => "openstack",
            Self::Unknown => "unknown",
        }
    }
}

impl fmt::Display for Provider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Detection {
    pub(crate) provider: Provider,
    pub(crate) instance_id: Option<String>,
}

pub(crate) fn detect(sources: &Sources) -> Detection {
    let dmi = Dmi::read(sources);
    let provider =
        from_dmi(&dmi, sources).or_else(|| from_environment(sources)).unwrap_or(Provider::Unknown);
    let instance_id = if provider == Provider::Aws { dmi.instance_id() } else { None };
    Detection { provider, instance_id }
}

struct Dmi {
    sys_vendor: String,
    product_name: String,
    product_version: String,
    bios_vendor: String,
    chassis_asset_tag: String,
    board_asset_tag: String,
}

impl Dmi {
    fn read(sources: &Sources) -> Self {
        let field =
            |name: &str| sources.read_sys(&format!("class/dmi/id/{name}")).unwrap_or_default();
        Self {
            sys_vendor: field("sys_vendor"),
            product_name: field("product_name"),
            product_version: field("product_version"),
            bios_vendor: field("bios_vendor"),
            chassis_asset_tag: field("chassis_asset_tag"),
            board_asset_tag: field("board_asset_tag"),
        }
    }

    fn is_aws(&self) -> bool {
        same(&self.sys_vendor, "Amazon EC2")
            || same(&self.bios_vendor, "Amazon EC2")
            || mentions(&self.product_version, "amazon")
            || mentions(&self.product_name, "amazon")
    }

    fn is_gcp(&self) -> bool {
        same(&self.product_name, "Google Compute Engine") || same(&self.sys_vendor, "Google")
    }

    fn is_azure(&self) -> bool {
        same(&self.chassis_asset_tag, AZURE_CHASSIS_ASSET_TAG)
            || (mentions(&self.sys_vendor, "Microsoft Corporation")
                && mentions(&self.product_name, "Virtual Machine"))
    }

    fn is_alibaba(&self) -> bool {
        mentions(&self.sys_vendor, "Alibaba Cloud") || mentions(&self.product_name, "Alibaba Cloud")
    }

    fn instance_id(&self) -> Option<String> {
        self.board_asset_tag.starts_with("i-").then(|| self.board_asset_tag.clone())
    }
}

fn from_dmi(dmi: &Dmi, sources: &Sources) -> Option<Provider> {
    let rules = [
        (Provider::Aws, dmi.is_aws() || xen_reports_ec2(sources)),
        (Provider::Gcp, dmi.is_gcp()),
        (Provider::Azure, dmi.is_azure()),
        (Provider::Oracle, mentions(&dmi.chassis_asset_tag, "OracleCloud.com")),
        (Provider::DigitalOcean, mentions(&dmi.sys_vendor, "DigitalOcean")),
        (Provider::Hetzner, mentions(&dmi.sys_vendor, "Hetzner")),
        (Provider::Alibaba, dmi.is_alibaba()),
        (Provider::Vultr, mentions(&dmi.sys_vendor, "Vultr")),
        (Provider::OpenStack, mentions(&dmi.product_name, "OpenStack")),
    ];
    rules.into_iter().find_map(|(provider, matched)| matched.then_some(provider))
}

fn from_environment(sources: &Sources) -> Option<Provider> {
    if sources.has_env("AWS_EXECUTION_ENV") || sources.has_env("AWS_REGION") {
        Some(Provider::Aws)
    } else if sources.has_env("K_SERVICE") {
        Some(Provider::Gcp)
    } else if sources.has_env("CONTAINER_APP_NAME") || sources.has_env("WEBSITE_SITE_NAME") {
        Some(Provider::Azure)
    } else {
        None
    }
}

fn xen_reports_ec2(sources: &Sources) -> bool {
    sources
        .read_sys("hypervisor/uuid")
        .is_some_and(|uuid| uuid.get(..3).is_some_and(|prefix| prefix.eq_ignore_ascii_case("ec2")))
}

fn same(value: &str, expected: &str) -> bool {
    value.eq_ignore_ascii_case(expected)
}

fn mentions(value: &str, needle: &str) -> bool {
    value.to_ascii_lowercase().contains(&needle.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::{Provider, detect};
    use crate::testing::FakeHost;

    fn provider_of(host: &FakeHost) -> Provider {
        detect(&host.sources()).provider
    }

    #[test]
    fn nothing_identifies_an_unknown_provider() {
        let detection = detect(&FakeHost::new().sources());
        assert_eq!(detection.provider, Provider::Unknown);
        assert_eq!(detection.instance_id, None);
    }

    #[test]
    fn aws_nitro_is_recognized_by_vendor_and_exposes_the_instance_id() {
        let host = FakeHost::new()
            .dmi("sys_vendor", "Amazon EC2\n")
            .dmi("product_name", "m5.large")
            .dmi("board_asset_tag", "i-0123456789abcdef0");
        let detection = detect(&host.sources());
        assert_eq!(detection.provider, Provider::Aws);
        assert_eq!(detection.instance_id.as_deref(), Some("i-0123456789abcdef0"));
    }

    #[test]
    fn aws_is_recognized_by_the_bios_vendor() {
        let host = FakeHost::new().dmi("bios_vendor", "amazon ec2");
        assert_eq!(provider_of(&host), Provider::Aws);
    }

    #[test]
    fn older_aws_xen_instances_are_recognized_by_version_or_hypervisor_uuid() {
        let by_version = FakeHost::new().dmi("product_version", "4.11.amazon");
        assert_eq!(provider_of(&by_version), Provider::Aws);
        let by_uuid =
            FakeHost::new().sys("hypervisor/uuid", "EC2E1916-9099-7CAF-FD21-012345ABCDEF");
        assert_eq!(provider_of(&by_uuid), Provider::Aws);
    }

    #[test]
    fn an_asset_tag_that_is_not_an_instance_id_is_ignored() {
        let host = FakeHost::new().dmi("sys_vendor", "Amazon EC2").dmi("board_asset_tag", "unset");
        assert_eq!(detect(&host.sources()).instance_id, None);
    }

    #[test]
    fn the_instance_id_is_only_reported_for_aws() {
        let host = FakeHost::new()
            .dmi("sys_vendor", "Google")
            .dmi("board_asset_tag", "i-0123456789abcdef0");
        let detection = detect(&host.sources());
        assert_eq!(detection.provider, Provider::Gcp);
        assert_eq!(detection.instance_id, None);
    }

    #[test]
    fn gcp_is_recognized_by_product_or_vendor() {
        let by_product = FakeHost::new().dmi("product_name", "Google Compute Engine");
        assert_eq!(provider_of(&by_product), Provider::Gcp);
        let by_vendor = FakeHost::new().dmi("sys_vendor", "Google");
        assert_eq!(provider_of(&by_vendor), Provider::Gcp);
    }

    #[test]
    fn azure_is_recognized_by_asset_tag_or_vendor_and_product() {
        let by_tag = FakeHost::new().dmi("chassis_asset_tag", "7783-7084-3265-9085-8269-3286-77");
        assert_eq!(provider_of(&by_tag), Provider::Azure);
        let by_names = FakeHost::new()
            .dmi("sys_vendor", "Microsoft Corporation")
            .dmi("product_name", "Virtual Machine");
        assert_eq!(provider_of(&by_names), Provider::Azure);
        let hyper_v_only = FakeHost::new().dmi("sys_vendor", "Microsoft Corporation");
        assert_eq!(provider_of(&hyper_v_only), Provider::Unknown);
    }

    #[test]
    fn the_smaller_clouds_are_recognized_by_dmi() {
        let cases = [
            ("chassis_asset_tag", "OracleCloud.com", Provider::Oracle),
            ("sys_vendor", "DigitalOcean", Provider::DigitalOcean),
            ("sys_vendor", "Hetzner", Provider::Hetzner),
            ("sys_vendor", "Alibaba Cloud", Provider::Alibaba),
            ("product_name", "Alibaba Cloud ECS", Provider::Alibaba),
            ("sys_vendor", "Vultr", Provider::Vultr),
            ("product_name", "OpenStack Nova", Provider::OpenStack),
        ];
        for (field, value, expected) in cases {
            let host = FakeHost::new().dmi(field, value);
            assert_eq!(provider_of(&host), expected, "{field}={value}");
        }
    }

    #[test]
    fn environment_hints_apply_only_when_dmi_says_nothing() {
        let cases = [
            ("AWS_EXECUTION_ENV", "AWS_ECS_FARGATE", Provider::Aws),
            ("AWS_REGION", "eu-west-1", Provider::Aws),
            ("K_SERVICE", "api", Provider::Gcp),
            ("CONTAINER_APP_NAME", "api", Provider::Azure),
            ("WEBSITE_SITE_NAME", "api", Provider::Azure),
        ];
        for (key, value, expected) in cases {
            let host = FakeHost::new().env(key, value);
            assert_eq!(provider_of(&host), expected, "{key}");
        }
    }

    #[test]
    fn dmi_wins_over_environment_hints() {
        let host = FakeHost::new().dmi("sys_vendor", "Hetzner").env("AWS_REGION", "eu-west-1");
        assert_eq!(provider_of(&host), Provider::Hetzner);
    }

    #[test]
    fn empty_environment_hints_are_ignored() {
        let host = FakeHost::new().env("AWS_REGION", "");
        assert_eq!(provider_of(&host), Provider::Unknown);
    }

    #[test]
    fn as_str_matches_the_serialized_name() {
        for variant in [
            Provider::Aws,
            Provider::Gcp,
            Provider::Azure,
            Provider::Oracle,
            Provider::DigitalOcean,
            Provider::Hetzner,
            Provider::Alibaba,
            Provider::Vultr,
            Provider::OpenStack,
            Provider::Unknown,
        ] {
            let serialized = serde_json::to_string(&variant).unwrap();
            assert_eq!(serialized, format!("\"{}\"", variant.as_str()));
            assert_eq!(variant.to_string(), variant.as_str());
        }
    }
}
