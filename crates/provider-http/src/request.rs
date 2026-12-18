use std::time::Duration;

use serde::de::DeserializeOwned;
use sysora_provider::{Cancel, ErrorKind, ProviderError};
use sysora_secret::Secret;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

#[derive(Debug)]
pub enum HeaderValue<'a> {
    Plain(&'a str),
    Bearer(&'a Secret),
    Secret(&'a Secret),
}

#[derive(Debug)]
pub struct Request<'a> {
    pub method: Method,
    pub url: &'a str,
    pub headers: Vec<(&'a str, HeaderValue<'a>)>,
    pub body: Option<&'a [u8]>,
    pub watched: Vec<&'a Secret>,
    pub timeout: Duration,
    pub max_response_bytes: usize,
    pub cancel: &'a Cancel,
}

impl<'a> Request<'a> {
    pub fn get(
        url: &'a str,
        timeout: Duration,
        max_response_bytes: usize,
        cancel: &'a Cancel,
    ) -> Self {
        Self {
            method: Method::Get,
            url,
            headers: Vec::new(),
            body: None,
            watched: Vec::new(),
            timeout,
            max_response_bytes,
            cancel,
        }
    }

    pub fn post_json(
        url: &'a str,
        body: &'a [u8],
        timeout: Duration,
        max_response_bytes: usize,
        cancel: &'a Cancel,
    ) -> Self {
        Self {
            method: Method::Post,
            url,
            headers: vec![("content-type", HeaderValue::Plain("application/json"))],
            body: Some(body),
            watched: Vec::new(),
            timeout,
            max_response_bytes,
            cancel,
        }
    }

    #[must_use]
    pub fn header(mut self, name: &'a str, value: &'a str) -> Self {
        self.headers.push((name, HeaderValue::Plain(value)));
        self
    }

    #[must_use]
    pub fn bearer(mut self, secret: &'a Secret) -> Self {
        self.headers.push(("authorization", HeaderValue::Bearer(secret)));
        self
    }

    #[must_use]
    pub fn secret_header(mut self, name: &'a str, secret: &'a Secret) -> Self {
        self.headers.push((name, HeaderValue::Secret(secret)));
        self
    }

    #[must_use]
    pub fn watch(mut self, secret: &'a Secret) -> Self {
        self.watched.push(secret);
        self
    }

    pub fn carries_secret(&self) -> bool {
        self.headers
            .iter()
            .any(|(_, value)| matches!(value, HeaderValue::Bearer(_) | HeaderValue::Secret(_)))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn json<T: DeserializeOwned>(&self) -> Result<T, ProviderError> {
        serde_json::from_slice(&self.body).map_err(|error| {
            let (line, column) = (error.line(), error.column());
            let message = match error.classify() {
                serde_json::error::Category::Data => {
                    format!("the reply does not have the documented shape (line {line}, column {column})")
                }
                _ => format!("the reply is not valid JSON (line {line}, column {column})"),
            };
            ProviderError::new(ErrorKind::InvalidResponse, message)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::{Value, json};
    use sysora_provider::{Cancel, ErrorKind};
    use sysora_secret::Secret;

    use super::{Method, Request, Response};

    fn response(body: &str) -> Response {
        Response { status: 200, content_type: None, body: body.as_bytes().to_vec() }
    }

    #[test]
    fn a_request_knows_whether_it_carries_a_secret() {
        let cancel = Cancel::new();
        let secret = Secret::from_text("sk-test-0123456789");
        let plain = Request::get("http://127.0.0.1/", Duration::from_secs(1), 10, &cancel);
        assert!(!plain.carries_secret());
        assert_eq!(plain.method, Method::Get);
        let bearer =
            Request::get("http://127.0.0.1/", Duration::from_secs(1), 10, &cancel).bearer(&secret);
        assert!(bearer.carries_secret());
        let keyed =
            Request::post_json("http://127.0.0.1/", b"{}", Duration::from_secs(1), 10, &cancel)
                .secret_header("x-api-key", &secret);
        assert!(keyed.carries_secret());
        assert!(!format!("{keyed:?}").contains("0123456789"));
    }

    #[test]
    fn a_watched_value_is_not_a_header_and_never_prints() {
        let cancel = Cancel::new();
        let secret = Secret::from_text("AKIAEXAMPLE0123456789");
        let request =
            Request::get("http://127.0.0.1/", Duration::from_secs(1), 10, &cancel).watch(&secret);
        assert_eq!(request.watched.len(), 1);
        assert!(request.headers.is_empty());
        assert!(!request.carries_secret());
        assert!(!format!("{request:?}").contains("0123456789"));
    }

    #[test]
    fn a_reply_that_is_not_json_names_the_place_but_never_the_content() {
        let error = response("{\"key\": sk-leak-0123456789}").json::<Value>().unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidResponse);
        assert!(error.message().contains("not valid JSON"), "{error}");
        assert!(!error.message().contains("0123456789"));
    }

    #[test]
    fn a_reply_of_the_wrong_shape_does_not_echo_its_values() {
        let error = response(r#"{"count": "sk-leak-0123456789"}"#)
            .json::<std::collections::HashMap<String, u32>>()
            .unwrap_err();
        assert!(error.message().contains("documented shape"), "{error}");
        assert!(!error.message().contains("0123456789"), "{error}");
        assert_eq!(response(r#"{"a": 1}"#).json::<Value>().unwrap(), json!({"a": 1}));
    }
}
