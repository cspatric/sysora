use std::io::Read;

use sha2::{Digest, Sha256};

use crate::config::TokenEntry;
use crate::pins::{hex, sha256_hex};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    pub name: String,
    pub authenticated: bool,
    pub requests_per_minute: u32,
    pub max_response_bytes: usize,
}

impl Caller {
    pub fn local() -> Self {
        Self {
            name: "local".to_owned(),
            authenticated: false,
            requests_per_minute: 600,
            max_response_bytes: 256 * 1024,
        }
    }

    pub fn anonymous() -> Self {
        Self {
            name: "anonymous".to_owned(),
            authenticated: false,
            requests_per_minute: 30,
            max_response_bytes: 64 * 1024,
        }
    }
}

pub fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0_u8;
    for (a, b) in left.iter().zip(right) {
        difference |= a ^ b;
    }
    std::hint::black_box(difference) == 0
}

fn hex_to_bytes(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 {
        return None;
    }
    let mut out = [0_u8; 32];
    for (index, pair) in text.as_bytes().chunks(2).enumerate() {
        let high = char::from(pair[0]).to_digit(16)?;
        let low = char::from(pair[1]).to_digit(16)?;
        out[index] = u8::try_from(high * 16 + low).ok()?;
    }
    Some(out)
}

#[derive(Clone, Debug)]
pub struct Auth {
    entries: Vec<(TokenEntry, [u8; 32])>,
}

impl Auth {
    pub fn new(tokens: &[TokenEntry]) -> Self {
        let entries = tokens
            .iter()
            .filter_map(|token| {
                hex_to_bytes(&token.sha256.to_ascii_lowercase()).map(|bytes| (token.clone(), bytes))
            })
            .collect();
        Self { entries }
    }

    pub fn required(&self) -> bool {
        !self.entries.is_empty()
    }

    pub fn authenticate(&self, presented: &str) -> Option<Caller> {
        let digest = Sha256::digest(presented.as_bytes());
        let mut found: Option<&TokenEntry> = None;
        for (entry, stored) in &self.entries {
            if constant_time_eq(digest.as_slice(), stored) {
                found = Some(entry);
            }
        }
        found.map(|entry| Caller {
            name: entry.name.clone(),
            authenticated: true,
            requests_per_minute: entry.requests_per_minute,
            max_response_bytes: entry.max_response_bytes,
        })
    }
}

pub fn bearer_token(header: &str) -> Option<&str> {
    let (scheme, token) = header.split_once(' ')?;
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty() && token.len() <= 512)
        .then_some(token.trim())
}

pub fn hash_token(token: &str) -> String {
    sha256_hex(token.as_bytes())
}

pub fn generate_token() -> Result<(String, String), std::io::Error> {
    let mut bytes = [0_u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let token = hex(&bytes);
    let hash = hash_token(&token);
    Ok((token, hash))
}

#[cfg(test)]
mod tests {
    use super::{Auth, bearer_token, constant_time_eq, generate_token, hash_token};
    use crate::config::TokenEntry;

    fn entry(name: &str, token: &str) -> TokenEntry {
        TokenEntry {
            name: name.to_owned(),
            sha256: hash_token(token),
            requests_per_minute: 5,
            max_response_bytes: 1000,
        }
    }

    #[test]
    fn only_the_exact_token_authenticates_and_limits_come_from_its_entry() {
        let auth = Auth::new(&[entry("ops", "alpha-token"), entry("ci", "beta-token")]);
        assert!(auth.required());
        let caller = auth.authenticate("beta-token").unwrap();
        assert_eq!(
            (caller.name.as_str(), caller.requests_per_minute, caller.authenticated),
            ("ci", 5, true)
        );
        for wrong in ["", "alpha-toke", "alpha-token ", "ALPHA-TOKEN", "beta-token\n"] {
            assert!(auth.authenticate(wrong).is_none(), "{wrong:?}");
        }
        assert!(!Auth::new(&[]).required());
    }

    #[test]
    fn comparison_is_exact_and_headers_are_parsed_strictly() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
        assert_eq!(bearer_token("Bearer abc"), Some("abc"));
        assert_eq!(bearer_token("bearer abc"), Some("abc"));
        for bad in ["Basic abc", "Bearer", "Bearer ", "abc"] {
            assert_eq!(bearer_token(bad), None, "{bad}");
        }
        let (token, hash) = generate_token().unwrap();
        assert_eq!(token.len(), 64);
        assert_eq!(hash, hash_token(&token));
        assert_ne!(generate_token().unwrap().0, token);
    }

    #[test]
    fn malformed_stored_hashes_never_match() {
        let broken = TokenEntry {
            name: "x".to_owned(),
            sha256: "zz".repeat(32),
            requests_per_minute: 1,
            max_response_bytes: 1,
        };
        assert!(!Auth::new(&[broken]).required());
    }
}
