use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{
    ECDSA_P256_SHA256_ASN1, ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair,
    UnparsedPublicKey,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::error::TransportError;
use crate::fingerprint::{Fingerprint, FingerprintError};

const ENROLL_CONTEXT: &[u8] = b"sysora-enroll-v1";
const RENEW_CONTEXT: &[u8] = b"sysora-renew-v1";
const TOKEN_PREFIX: &str = "sysora1";
const LABEL_INFO: &str = "SYSORA IDENTITY";
const LABEL_KEY: &str = "PRIVATE KEY";
const LABEL_CERTIFICATE: &str = "CERTIFICATE";
const MAX_IDENTITY_FILE_BYTES: u64 = 64 * 1024;

#[derive(Clone)]
pub struct ClientKey {
    pkcs8: Vec<u8>,
    public: Vec<u8>,
}

impl ClientKey {
    pub fn generate() -> Result<Self, TransportError> {
        let rng = SystemRandom::new();
        let document = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng)
            .map_err(|_| {
                TransportError::Credential("the system cannot generate a key".to_owned())
            })?;
        Self::from_pkcs8(document.as_ref().to_vec())
    }

    pub fn from_pkcs8(pkcs8: Vec<u8>) -> Result<Self, TransportError> {
        let rng = SystemRandom::new();
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &pkcs8, &rng)
            .map_err(|_| {
                TransportError::Credential("the private key is not a P-256 key".to_owned())
            })?;
        let public = pair.public_key().as_ref().to_vec();
        Ok(Self { pkcs8, public })
    }

    #[must_use]
    pub fn public_key(&self) -> &[u8] {
        &self.public
    }

    #[must_use]
    pub fn pkcs8(&self) -> &[u8] {
        &self.pkcs8
    }

    pub fn sign(&self, message: &[u8]) -> Result<Vec<u8>, TransportError> {
        let rng = SystemRandom::new();
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &self.pkcs8, &rng)
            .map_err(|_| TransportError::Credential("the private key is not usable".to_owned()))?;
        let signature = pair
            .sign(&rng, message)
            .map_err(|_| TransportError::Credential("signing failed".to_owned()))?;
        Ok(signature.as_ref().to_vec())
    }

    #[must_use]
    pub fn private_key_der(&self) -> PrivateKeyDer<'static> {
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.pkcs8.clone()))
    }
}

impl fmt::Debug for ClientKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientKey").field("private", &"<withheld>").finish_non_exhaustive()
    }
}

pub fn verify_signature(
    public_key: &[u8],
    message: &[u8],
    signature: &[u8],
) -> Result<(), TransportError> {
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, public_key).verify(message, signature).map_err(
        |_| TransportError::Credential("the proof of possession does not verify".to_owned()),
    )
}

#[must_use]
pub fn enrollment_transcript(
    token_hash: &Fingerprint,
    hub_pin: &Fingerprint,
    public_key: &[u8],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(ENROLL_CONTEXT.len() + 64 + public_key.len());
    out.extend_from_slice(ENROLL_CONTEXT);
    out.extend_from_slice(token_hash.as_bytes());
    out.extend_from_slice(hub_pin.as_bytes());
    out.extend_from_slice(public_key);
    out
}

#[must_use]
pub fn renewal_transcript(session_id: u64, hub_pin: &Fingerprint, public_key: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(RENEW_CONTEXT.len() + 40 + public_key.len());
    out.extend_from_slice(RENEW_CONTEXT);
    out.extend_from_slice(&session_id.to_be_bytes());
    out.extend_from_slice(hub_pin.as_bytes());
    out.extend_from_slice(public_key);
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TokenError {
    #[error("an enrollment token starts with `sysora1.`")]
    Prefix,
    #[error("an enrollment token has three parts separated by dots")]
    Shape,
    #[error("the Hub pin in the token is not valid: {0}")]
    Pin(FingerprintError),
    #[error("the secret in the token is not 64 hexadecimal characters")]
    Secret,
}

#[derive(Clone, PartialEq, Eq)]
pub struct EnrollmentToken {
    pin: Fingerprint,
    secret: [u8; 32],
}

impl EnrollmentToken {
    pub fn generate(pin: Fingerprint) -> Result<Self, TransportError> {
        let mut secret = [0_u8; 32];
        SystemRandom::new()
            .fill(&mut secret)
            .map_err(|_| TransportError::Credential("the system has no randomness".to_owned()))?;
        Ok(Self { pin, secret })
    }

    #[must_use]
    pub fn from_parts(pin: Fingerprint, secret: [u8; 32]) -> Self {
        Self { pin, secret }
    }

    pub fn parse(text: &str) -> Result<Self, TokenError> {
        let mut parts = text.trim().split('.');
        let prefix = parts.next().ok_or(TokenError::Shape)?;
        if prefix != TOKEN_PREFIX {
            return Err(TokenError::Prefix);
        }
        let pin = parts.next().ok_or(TokenError::Shape)?;
        let secret = parts.next().ok_or(TokenError::Shape)?;
        if parts.next().is_some() {
            return Err(TokenError::Shape);
        }
        let pin = Fingerprint::from_hex(pin).map_err(TokenError::Pin)?;
        let secret = Fingerprint::from_hex(secret).map_err(|_| TokenError::Secret)?;
        Ok(Self { pin, secret: *secret.as_bytes() })
    }

    #[must_use]
    pub fn pin(&self) -> Fingerprint {
        self.pin
    }

    #[must_use]
    pub fn secret(&self) -> &[u8; 32] {
        &self.secret
    }

    #[must_use]
    pub fn secret_hash(&self) -> Fingerprint {
        Fingerprint::of(&self.secret)
    }

    #[must_use]
    pub fn encode(&self) -> String {
        format!("{TOKEN_PREFIX}.{}.{}", self.pin, Fingerprint::from_bytes(self.secret))
    }
}

impl fmt::Debug for EnrollmentToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EnrollmentToken")
            .field("pin", &self.pin)
            .field("secret", &"<withheld>")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityInfo {
    pub host_id: String,
    pub tenant: String,
    pub hub_pin: String,
    pub not_after_ms: u64,
    pub renew_after_ms: u64,
}

#[derive(Clone)]
pub struct Identity {
    info: IdentityInfo,
    key: ClientKey,
    certificate: Vec<u8>,
}

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Identity")
            .field("info", &self.info)
            .field("fingerprint", &self.fingerprint())
            .finish_non_exhaustive()
    }
}

impl Identity {
    #[must_use]
    pub fn new(info: IdentityInfo, key: ClientKey, certificate: Vec<u8>) -> Self {
        Self { info, key, certificate }
    }

    #[must_use]
    pub fn info(&self) -> &IdentityInfo {
        &self.info
    }

    #[must_use]
    pub fn key(&self) -> &ClientKey {
        &self.key
    }

    #[must_use]
    pub fn certificate_der(&self) -> &[u8] {
        &self.certificate
    }

    #[must_use]
    pub fn fingerprint(&self) -> Fingerprint {
        Fingerprint::of(&self.certificate)
    }

    #[must_use]
    pub fn chain(&self) -> Vec<CertificateDer<'static>> {
        vec![CertificateDer::from(self.certificate.clone())]
    }

    #[must_use]
    pub fn needs_renewal(&self, now_ms: u64) -> bool {
        now_ms >= self.info.renew_after_ms
    }

    #[must_use]
    pub fn is_expired(&self, now_ms: u64) -> bool {
        now_ms >= self.info.not_after_ms
    }

    pub fn load(path: &Path) -> Result<Option<Self>, TransportError> {
        let metadata = match fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if metadata.mode() & 0o077 != 0 {
            return Err(TransportError::Config(format!(
                "{} is readable by other users; run `chmod 600` on it",
                path.display()
            )));
        }
        if metadata.len() > MAX_IDENTITY_FILE_BYTES {
            return Err(TransportError::Config(format!(
                "{} is larger than {MAX_IDENTITY_FILE_BYTES} bytes",
                path.display()
            )));
        }
        let text = fs::read_to_string(path)?;
        let blocks = pem::parse_many(&text).map_err(|error| {
            TransportError::Config(format!("{} is not a PEM file: {error}", path.display()))
        })?;
        let find = |label: &str| blocks.iter().find(|block| block.tag() == label);
        let info = find(LABEL_INFO).ok_or_else(|| {
            TransportError::Config("the identity file has no metadata".to_owned())
        })?;
        let info: IdentityInfo = serde_json::from_slice(info.contents())
            .map_err(|error| TransportError::Config(format!("identity metadata: {error}")))?;
        let key = find(LABEL_KEY).ok_or_else(|| {
            TransportError::Config("the identity file has no private key".to_owned())
        })?;
        let certificate = find(LABEL_CERTIFICATE).ok_or_else(|| {
            TransportError::Config("the identity file has no certificate".to_owned())
        })?;
        Ok(Some(Self {
            info,
            key: ClientKey::from_pkcs8(key.contents().to_vec())?,
            certificate: certificate.contents().to_vec(),
        }))
    }

    pub fn save(&self, path: &Path) -> Result<(), TransportError> {
        let metadata = serde_json::to_vec(&self.info)
            .map_err(|error| TransportError::Config(format!("identity metadata: {error}")))?;
        let blocks = [
            pem::Pem::new(LABEL_INFO, metadata),
            pem::Pem::new(LABEL_KEY, self.key.pkcs8().to_vec()),
            pem::Pem::new(LABEL_CERTIFICATE, self.certificate.clone()),
        ];
        let text = pem::encode_many(&blocks);
        let temporary = path.with_extension("tmp");
        let _ = fs::remove_file(&temporary);
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)?;
        Ok(())
    }
}
