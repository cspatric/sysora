use std::fmt::Write as _;

use sysora_protocol::{MAX_ID_LEN, MAX_NAME_LEN};

use crate::error::SdkError;

pub(crate) const MAX_CURSOR_BYTES: usize = 1024;

pub(crate) fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

pub(crate) fn check_id(kind: &str, text: &str) -> Result<(), SdkError> {
    if text.is_empty() || text.len() > MAX_ID_LEN {
        return Err(SdkError::Config(format!("{kind} must be from 1 to {MAX_ID_LEN} bytes")));
    }
    Ok(())
}

pub(crate) fn check_tenant(text: &str) -> Result<(), SdkError> {
    let valid = !text.is_empty()
        && text.len() <= MAX_NAME_LEN
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'));
    if valid {
        Ok(())
    } else {
        Err(SdkError::Config(
            "a tenant is 1 to 64 characters from letters, digits, dot, underscore and dash"
                .to_owned(),
        ))
    }
}

pub(crate) fn check_cursor(text: &str) -> Result<(), SdkError> {
    if text.is_empty() || text.len() > MAX_CURSOR_BYTES {
        return Err(SdkError::Protocol(
            "the Hub sent a cursor this client will not use".to_owned(),
        ));
    }
    Ok(())
}

pub(crate) fn check_progress(
    next: &str,
    current: Option<&str>,
    empty: bool,
    max: usize,
) -> Result<(), SdkError> {
    if next.is_empty() || next.len() > max {
        return Err(SdkError::Protocol(
            "the Hub sent a cursor this client will not use".to_owned(),
        ));
    }
    if empty || current == Some(next) {
        return Err(SdkError::Protocol("the Hub sent a cursor that does not advance".to_owned()));
    }
    Ok(())
}

#[derive(Debug, Default)]
pub(crate) struct Params(Vec<(&'static str, String)>);

impl Params {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn add(mut self, key: &'static str, value: impl Into<String>) -> Self {
        self.0.push((key, value.into()));
        self
    }

    pub(crate) fn maybe(self, key: &'static str, value: Option<&str>) -> Self {
        match value {
            Some(value) => self.add(key, value),
            None => self,
        }
    }

    pub(crate) fn target(&self, path: &str) -> String {
        let mut out = path.to_owned();
        for (index, (key, value)) in self.0.iter().enumerate() {
            out.push(if index == 0 { '?' } else { '&' });
            out.push_str(key);
            out.push('=');
            out.push_str(&encode(value));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::{Params, check_cursor, check_id, check_progress, check_tenant, encode};

    #[test]
    fn encoding_leaves_only_unreserved_characters_and_escapes_everything_else() {
        assert_eq!(encode("abc-1_2.3~"), "abc-1_2.3~");
        assert_eq!(encode("a b&c=d?e#f/é\r\n"), "a%20b%26c%3Dd%3Fe%23f%2F%C3%A9%0D%0A");
    }

    #[test]
    fn parameters_become_a_query_with_every_value_encoded() {
        let target = Params::new()
            .add("tenant", "acme")
            .maybe("host", Some("h 1&x=2"))
            .maybe("id", None)
            .target("/v1/incidents");
        assert_eq!(target, "/v1/incidents?tenant=acme&host=h%201%26x%3D2");
        assert_eq!(Params::new().target("/v1/status"), "/v1/status");
    }

    #[test]
    fn ids_tenants_and_cursors_are_bounded() {
        assert!(check_id("a host id", "h-1").is_ok());
        assert!(check_id("a host id", "").is_err());
        assert!(check_id("a host id", &"x".repeat(129)).is_err());
        assert!(check_tenant("acme.prod_1-a").is_ok());
        for bad in ["", "a b", "a/b", "é", &"x".repeat(65)] {
            assert!(check_tenant(bad).is_err(), "{bad}");
        }
        assert!(check_cursor("1.00.00").is_ok());
        assert!(check_cursor("").is_err());
        assert!(check_cursor(&"1".repeat(1025)).is_err());
    }

    #[test]
    fn a_cursor_that_is_long_empty_repeated_or_attached_to_an_empty_page_is_refused() {
        assert!(check_progress("b", Some("a"), false, 8).is_ok());
        assert!(check_progress("b", None, false, 8).is_ok());
        assert!(check_progress("", None, false, 8).is_err());
        assert!(check_progress("123456789", None, false, 8).is_err());
        assert!(check_progress("a", Some("a"), false, 8).is_err());
        assert!(check_progress("b", Some("a"), true, 8).is_err());
    }
}
