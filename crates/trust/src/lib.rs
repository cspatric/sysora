#![doc = include_str!("../README.md")]

mod hex;
mod key;
mod keyring;
mod pack;
mod settings;

#[cfg(feature = "sign")]
mod sign;

pub use key::{KEY_PREFIX, KeyError, KeyId, PublicKey};
pub use keyring::{Keyring, PROJECT_KEYS, SIGNATURE_BYTES, VerifyError};
pub use pack::{MANIFEST_FILE, MAX_MANIFEST_BYTES, PackSignature, SIGNATURE_FILE, check_pack};
pub use settings::{MAX_KEYS, TrustProblem, TrustSettings};

#[cfg(feature = "sign")]
pub use sign::SigningKey;
