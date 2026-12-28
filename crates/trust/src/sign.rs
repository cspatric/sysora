use ed25519_compact::{KeyPair, Noise, Seed};

use crate::hex;
use crate::key::PublicKey;

pub struct SigningKey {
    pair: KeyPair,
}

impl std::fmt::Debug for SigningKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("SigningKey").field("public", &self.public().to_string()).finish()
    }
}

impl SigningKey {
    pub fn from_seed(seed: [u8; 32]) -> Self {
        Self { pair: KeyPair::from_seed(Seed::new(seed)) }
    }

    pub fn public(&self) -> PublicKey {
        let mut bytes = [0_u8; 32];
        bytes.copy_from_slice(&*self.pair.pk);
        PublicKey::from_bytes(bytes)
    }

    pub fn sign(&self, message: &[u8]) -> String {
        hex::encode(&*self.pair.sk.sign(message, None::<Noise>))
    }
}

#[cfg(test)]
mod tests {
    use super::SigningKey;
    use crate::Keyring;

    #[test]
    fn the_rfc_8032_seed_gives_the_published_key_and_signature() {
        let seed: [u8; 32] = [
            0x9d, 0x61, 0xb1, 0x9d, 0xef, 0xfd, 0x5a, 0x60, 0xba, 0x84, 0x4a, 0xf4, 0x92, 0xec,
            0x2c, 0xc4, 0x44, 0x49, 0xc5, 0x69, 0x7b, 0x32, 0x69, 0x19, 0x70, 0x3b, 0xac, 0x03,
            0x1c, 0xae, 0x7f, 0x60,
        ];
        let key = SigningKey::from_seed(seed);
        assert_eq!(
            key.public().to_string(),
            "ed25519:d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
        );
        assert_eq!(
            key.sign(b""),
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"
        );
        assert!(Keyring::new(vec![key.public()]).verify(b"hello", &key.sign(b"hello")).is_ok());
    }
}
