use std::sync::OnceLock;

use sha2::{Digest, Sha256};

pub(crate) const CSS: &str = include_str!("console.css");

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub(crate) fn base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk.first().copied().unwrap_or(0);
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        let group = (u32::from(first) << 16) | (u32::from(second) << 8) | u32::from(third);
        let sextet = |shift: u32| {
            let index = usize::try_from((group >> shift) & 63).unwrap_or(0);
            char::from(ALPHABET.get(index).copied().unwrap_or(b'A'))
        };
        out.push(sextet(18));
        out.push(sextet(12));
        out.push(if chunk.len() > 1 { sextet(6) } else { '=' });
        out.push(if chunk.len() > 2 { sextet(0) } else { '=' });
    }
    out
}

pub(crate) fn csp() -> &'static str {
    static POLICY: OnceLock<String> = OnceLock::new();
    POLICY.get_or_init(|| {
        let hash = base64(&Sha256::digest(CSS.as_bytes()));
        format!(
            "default-src 'none'; style-src 'sha256-{hash}'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
        )
    })
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    use super::{CSS, base64, csp};

    const CSS_BUDGET_BYTES: usize = 3072;

    #[test]
    fn base64_matches_the_standard_vectors() {
        for (input, expected) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(input.as_bytes()), expected);
        }
        assert_eq!(base64(&Sha256::digest(b"abc")), "ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=");
    }

    #[test]
    fn the_style_is_small_and_has_no_script_borders_or_shadows() {
        assert!(CSS.len() <= CSS_BUDGET_BYTES, "{} bytes", CSS.len());
        for forbidden in [
            "@import",
            "url(",
            "expression",
            "javascript",
            "border:",
            "border-top",
            "border-bottom",
            "border-left",
            "border-right",
            "border-width",
            "border-style",
            "border-color",
            "border-radius",
            "box-shadow",
            "text-shadow",
            "outline-style",
        ] {
            assert!(!CSS.contains(forbidden), "{forbidden}");
        }
    }

    #[test]
    fn the_policy_allows_nothing_but_the_embedded_style() {
        let policy = csp();
        assert!(policy.starts_with("default-src 'none'; style-src 'sha256-"));
        assert!(policy.ends_with("; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"));
        for forbidden in ["unsafe-inline", "unsafe-eval", "script-src", "*", "http:", "data:"] {
            assert!(!policy.contains(forbidden), "{forbidden}");
        }
        let hash = base64(&Sha256::digest(CSS.as_bytes()));
        assert!(policy.contains(&format!("'sha256-{hash}'")));
    }
}
