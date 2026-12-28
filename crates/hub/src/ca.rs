use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::IpAddr;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::Path;

use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, SanType,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sysora_transport::{Fingerprint, ServerIdentity};
use time::OffsetDateTime;

use crate::error::HubError;

const CA_NAME: &str = "Sysora Hub CA";
const CA_YEARS: i64 = 10;
const BACKDATE_SECONDS: i64 = 3600;
const SERVER_DAYS: i64 = 365;

struct RawKey(Vec<u8>);

impl rcgen::PublicKeyData for RawKey {
    fn der_bytes(&self) -> &[u8] {
        &self.0
    }

    fn algorithm(&self) -> &'static rcgen::SignatureAlgorithm {
        &rcgen::PKCS_ECDSA_P256_SHA256
    }
}

fn pki(error: impl std::fmt::Display) -> HubError {
    HubError::Pki(error.to_string())
}

fn instant(unix_ms: u64) -> Result<OffsetDateTime, HubError> {
    let seconds = i64::try_from(unix_ms / 1000).map_err(pki)?;
    OffsetDateTime::from_unix_timestamp(seconds).map_err(pki)
}

fn ca_params() -> Result<CertificateParams, HubError> {
    let mut params = CertificateParams::new(Vec::<String>::new()).map_err(pki)?;
    params.distinguished_name.push(DnType::CommonName, CA_NAME);
    params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    Ok(params)
}

pub struct Authority {
    issuer: Issuer<'static, KeyPair>,
    ca_der: CertificateDer<'static>,
    server: ServerMaterial,
}

struct ServerMaterial {
    chain: Vec<CertificateDer<'static>>,
    key: Vec<u8>,
}

impl std::fmt::Debug for Authority {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Authority").field("pin", &self.pin()).finish_non_exhaustive()
    }
}

fn private_dir(path: &Path) -> Result<(), HubError> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    let mode = fs::metadata(path)?.mode();
    if mode & 0o077 != 0 {
        return Err(HubError::Pki(format!(
            "{} must not be accessible by group or others (mode {:o})",
            path.display(),
            mode & 0o777
        )));
    }
    Ok(())
}

fn write_private(path: &Path, text: &str) -> Result<(), HubError> {
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

fn read_private(path: &Path) -> Result<String, HubError> {
    let mode = fs::metadata(path)?.mode();
    if mode & 0o077 != 0 {
        return Err(HubError::Pki(format!(
            "{} must be readable by its owner only (mode {:o})",
            path.display(),
            mode & 0o777
        )));
    }
    Ok(fs::read_to_string(path)?)
}

fn certificate_of(text: &str) -> Result<CertificateDer<'static>, HubError> {
    let block = pem::parse(text).map_err(pki)?;
    Ok(CertificateDer::from(block.contents().to_vec()))
}

impl Authority {
    pub fn open(data_dir: &Path, server_names: &[String], now_ms: u64) -> Result<Self, HubError> {
        let dir = data_dir.join("pki");
        fs::create_dir_all(data_dir)?;
        private_dir(&dir)?;
        let key_path = dir.join("ca.key");
        let cert_path = dir.join("ca.pem");
        if !key_path.exists() {
            if cert_path.exists() {
                return Err(HubError::Pki(
                    "ca.pem exists without ca.key, refusing to create a second authority"
                        .to_owned(),
                ));
            }
            let key = KeyPair::generate().map_err(pki)?;
            let mut params = ca_params()?;
            params.not_before = instant(now_ms)? - time::Duration::seconds(BACKDATE_SECONDS);
            params.not_after = instant(now_ms)? + time::Duration::days(CA_YEARS * 365);
            let certificate = params.self_signed(&key).map_err(pki)?;
            write_private(&key_path, &key.serialize_pem())?;
            write_private(&cert_path, &certificate.pem())?;
        }
        let key = KeyPair::from_pem(&read_private(&key_path)?).map_err(pki)?;
        let ca_der = certificate_of(&fs::read_to_string(&cert_path)?)?;
        let issuer = Issuer::new(ca_params()?, key);
        let server = Self::server_material(&issuer, &ca_der, server_names, now_ms)?;
        Ok(Self { issuer, ca_der, server })
    }

    fn server_material(
        issuer: &Issuer<'static, KeyPair>,
        ca_der: &CertificateDer<'static>,
        names: &[String],
        now_ms: u64,
    ) -> Result<ServerMaterial, HubError> {
        let key = KeyPair::generate().map_err(pki)?;
        let dns: Vec<String> =
            names.iter().filter(|name| name.parse::<IpAddr>().is_err()).cloned().collect();
        let mut params = CertificateParams::new(dns).map_err(pki)?;
        for name in names {
            if let Ok(address) = name.parse::<IpAddr>() {
                params.subject_alt_names.push(SanType::IpAddress(address));
            }
        }
        params.distinguished_name.push(DnType::CommonName, "Sysora Hub");
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        params.not_before = instant(now_ms)? - time::Duration::seconds(BACKDATE_SECONDS);
        params.not_after = instant(now_ms)? + time::Duration::days(SERVER_DAYS);
        let certificate = params.signed_by(&key, issuer).map_err(pki)?;
        Ok(ServerMaterial {
            chain: vec![certificate.der().clone(), ca_der.clone()],
            key: key.serialize_der(),
        })
    }

    #[must_use]
    pub fn pin(&self) -> Fingerprint {
        Fingerprint::of(self.ca_der.as_ref())
    }

    #[must_use]
    pub fn ca_der(&self) -> &CertificateDer<'static> {
        &self.ca_der
    }

    #[must_use]
    pub fn server_identity(&self) -> ServerIdentity {
        ServerIdentity {
            chain: self.server.chain.clone(),
            key: PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.server.key.clone())),
        }
    }

    pub fn issue_client(
        &self,
        public_key: &[u8],
        host_id: &str,
        now_ms: u64,
        lifetime_ms: u64,
    ) -> Result<Vec<u8>, HubError> {
        let params = client_params(host_id, now_ms, lifetime_ms)?;
        self.sign(&params, public_key)
    }

    pub fn issue_operator(
        &self,
        public_key: &[u8],
        operator_id: &str,
        tenant: &str,
        now_ms: u64,
        lifetime_ms: u64,
    ) -> Result<Vec<u8>, HubError> {
        let mut params = client_params(operator_id, now_ms, lifetime_ms)?;
        params.distinguished_name.push(DnType::OrganizationName, tenant);
        params.distinguished_name.push(DnType::OrganizationalUnitName, "operator");
        self.sign(&params, public_key)
    }

    fn sign(&self, params: &CertificateParams, public_key: &[u8]) -> Result<Vec<u8>, HubError> {
        let certificate =
            params.signed_by(&RawKey(public_key.to_vec()), &self.issuer).map_err(pki)?;
        Ok(certificate.der().to_vec())
    }
}

fn client_params(
    common_name: &str,
    now_ms: u64,
    lifetime_ms: u64,
) -> Result<CertificateParams, HubError> {
    let mut params = CertificateParams::new(Vec::<String>::new()).map_err(pki)?;
    params.distinguished_name.push(DnType::CommonName, common_name);
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
    params.not_before = instant(now_ms)? - time::Duration::seconds(BACKDATE_SECONDS);
    params.not_after = instant(now_ms.saturating_add(lifetime_ms))?;
    Ok(params)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use sysora_transport::ClientKey;

    use super::Authority;

    fn pki_dir(data_dir: &std::path::Path) -> std::path::PathBuf {
        data_dir.join("pki")
    }

    const NOW: u64 = 1_800_000_000_000;

    fn names() -> Vec<String> {
        vec!["localhost".to_owned(), "127.0.0.1".to_owned()]
    }

    #[test]
    fn the_authority_is_created_once_and_keeps_its_pin_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let first = Authority::open(dir.path(), &names(), NOW).unwrap();
        let second = Authority::open(dir.path(), &names(), NOW + 1000).unwrap();
        assert_eq!(first.pin(), second.pin());
    }

    #[test]
    fn the_private_key_is_private_and_a_loose_key_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        Authority::open(dir.path(), &names(), NOW).unwrap();
        let key = pki_dir(dir.path()).join("ca.key");
        assert_eq!(std::fs::metadata(&key).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(
            std::fs::metadata(pki_dir(dir.path())).unwrap().permissions().mode() & 0o777,
            0o700
        );
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o640)).unwrap();
        assert!(Authority::open(dir.path(), &names(), NOW).is_err());
    }

    #[test]
    fn a_loose_key_directory_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        Authority::open(dir.path(), &names(), NOW).unwrap();
        std::fs::set_permissions(pki_dir(dir.path()), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        assert!(Authority::open(dir.path(), &names(), NOW).is_err());
    }

    #[test]
    fn a_certificate_without_its_key_never_creates_a_second_authority() {
        let dir = tempfile::tempdir().unwrap();
        Authority::open(dir.path(), &names(), NOW).unwrap();
        std::fs::remove_file(pki_dir(dir.path()).join("ca.key")).unwrap();
        assert!(Authority::open(dir.path(), &names(), NOW).is_err());
    }

    #[test]
    fn client_certificates_are_issued_for_the_given_public_key() {
        let dir = tempfile::tempdir().unwrap();
        let authority = Authority::open(dir.path(), &names(), NOW).unwrap();
        let key = ClientKey::generate().unwrap();
        let certificate =
            authority.issue_client(key.public_key(), "host-1", NOW, 86_400_000).unwrap();
        assert!(certificate.len() > 100);
        assert_eq!(authority.server_identity().chain.len(), 2);
    }
}
