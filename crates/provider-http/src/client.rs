use std::io::{self, Read};
use std::ops::ControlFlow;
use std::sync::Arc;
use std::time::Duration;

use rustls::crypto::CryptoProvider;
use sysora_provider::{ErrorKind, ProviderError, snippet};
use sysora_secret::Redactor;
use ureq::tls::{TlsConfig, TlsProvider};
use ureq::{Agent, RequestBuilder};
use zeroize::Zeroizing;

use crate::lines::LineReader;
use crate::policy::check_url;
use crate::request::{HeaderValue, Method, Request, Response};

pub const MAX_REQUEST_BYTES: usize = 16 * 1024 * 1024;
const USER_AGENT: &str = concat!("sysora-provider/", env!("CARGO_PKG_VERSION"));
const HEAD_LIMIT: usize = 64 * 1024;
const ERROR_BODY_LIMIT: u64 = 16 * 1024;
const ERROR_SNIPPET: usize = 300;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const LINE_LIMIT: usize = 1024 * 1024;
const READ_CHUNK: usize = 8192;

#[derive(Clone, Debug)]
pub struct HttpClient {
    agent: Agent,
}

impl Default for HttpClient {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpClient {
    pub fn new() -> Self {
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .unversioned_rustls_crypto_provider(crypto_provider())
            .build();
        let config = Agent::config_builder()
            .tls_config(tls)
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .max_idle_connections(0)
            .max_response_header_size(HEAD_LIMIT)
            .user_agent(USER_AGENT)
            .build();
        Self { agent: Agent::new_with_config(config) }
    }

    pub fn verifies_certificates(&self) -> bool {
        !self.agent.config().tls_config().disable_verification()
    }

    pub fn follows_redirects(&self) -> bool {
        self.agent.config().max_redirects() > 0
    }

    pub fn uses_a_proxy(&self) -> bool {
        self.agent.config().proxy().is_some()
    }

    pub fn send(&self, request: &Request<'_>) -> Result<Response, ProviderError> {
        let redactor = redactor_for(request);
        let mut response = self.open(request, &redactor)?;
        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let limit = u64::try_from(request.max_response_bytes).unwrap_or(u64::MAX);
        let body = response
            .body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()
            .map_err(|error| map_error(&error).redacted(&redactor))?;
        Ok(Response { status, content_type, body })
    }

    pub fn stream_lines(
        &self,
        request: &Request<'_>,
        on_line: &mut dyn FnMut(&[u8]) -> ControlFlow<()>,
    ) -> Result<(), ProviderError> {
        let redactor = redactor_for(request);
        let mut response = self.open(request, &redactor)?;
        let limit = u64::try_from(request.max_response_bytes).unwrap_or(u64::MAX);
        let mut reader = response.body_mut().with_config().limit(limit).reader();
        let mut lines = LineReader::new(LINE_LIMIT);
        let mut chunk = [0_u8; READ_CHUNK];
        loop {
            request.cancel.check()?;
            let read = match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => read,
                Err(error) => return Err(map_io(error, &redactor)),
            };
            for line in lines.push(&chunk[..read]).map_err(|error| error.redacted(&redactor))? {
                if on_line(&line).is_break() {
                    return Ok(());
                }
            }
        }
        if let Some(rest) = lines.finish() {
            let _ = on_line(&rest);
        }
        Ok(())
    }

    fn open(
        &self,
        request: &Request<'_>,
        redactor: &Redactor,
    ) -> Result<ureq::http::Response<ureq::Body>, ProviderError> {
        request.cancel.check()?;
        check_url(request.url, request.carries_secret())?;
        if request.body.is_some_and(|body| body.len() > MAX_REQUEST_BYTES) {
            return Err(ProviderError::new(
                ErrorKind::BadRequest,
                format!("the request body is larger than the limit of {MAX_REQUEST_BYTES} bytes"),
            ));
        }
        let headers = header_values(request)?;
        let connect = CONNECT_TIMEOUT.min(request.timeout);
        let outcome = match request.method {
            Method::Get => {
                let builder = self
                    .agent
                    .get(request.url)
                    .config()
                    .timeout_global(Some(request.timeout))
                    .timeout_connect(Some(connect))
                    .build();
                apply(builder, &headers).call()
            }
            Method::Post => {
                let builder = self
                    .agent
                    .post(request.url)
                    .config()
                    .timeout_global(Some(request.timeout))
                    .timeout_connect(Some(connect))
                    .build();
                apply(builder, &headers).send(request.body.unwrap_or_default())
            }
        };
        let mut response = outcome.map_err(|error| map_error(&error).redacted(redactor))?;
        let status = response.status().as_u16();
        if (200..300).contains(&status) {
            return Ok(response);
        }
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<u64>().ok())
            .map(Duration::from_secs);
        let body = response
            .body_mut()
            .with_config()
            .limit(ERROR_BODY_LIMIT)
            .read_to_vec()
            .unwrap_or_default();
        let text = redactor.redact(&snippet(&body, ERROR_SNIPPET)).into_owned();
        Err(ProviderError::from_status(status, &text, retry_after))
    }
}

#[allow(deprecated)]
fn crypto_provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn redactor_for(request: &Request<'_>) -> Redactor {
    let mut redactor = Redactor::new();
    for (_, value) in &request.headers {
        if let HeaderValue::Bearer(secret) | HeaderValue::Secret(secret) = value {
            redactor.watch(secret);
        }
    }
    for secret in &request.watched {
        redactor.watch(secret);
    }
    redactor
}

fn header_values(request: &Request<'_>) -> Result<Vec<(String, Zeroizing<String>)>, ProviderError> {
    let mut values = Vec::with_capacity(request.headers.len());
    for (name, value) in &request.headers {
        let text = match value {
            HeaderValue::Plain(text) => Zeroizing::new((*text).to_owned()),
            HeaderValue::Bearer(secret) => {
                Zeroizing::new(format!("Bearer {}", secret_text(secret)?))
            }
            HeaderValue::Secret(secret) => Zeroizing::new(secret_text(secret)?.to_owned()),
        };
        if text.chars().any(char::is_control) || name.chars().any(|c| c.is_control() || c == ':') {
            return Err(ProviderError::new(
                ErrorKind::Misconfigured,
                format!("the header `{name}` holds a control character"),
            ));
        }
        values.push(((*name).to_owned(), text));
    }
    Ok(values)
}

fn secret_text(secret: &sysora_secret::Secret) -> Result<&str, ProviderError> {
    secret.expose_text().ok_or_else(|| {
        ProviderError::new(ErrorKind::Credential, "the credential is not valid text")
    })
}

fn apply<B>(
    mut builder: RequestBuilder<B>,
    headers: &[(String, Zeroizing<String>)],
) -> RequestBuilder<B> {
    for (name, value) in headers {
        builder = builder.header(name.as_str(), value.as_str());
    }
    builder
}

fn map_io(error: io::Error, redactor: &Redactor) -> ProviderError {
    map_error(&ureq::Error::from(error)).redacted(redactor)
}

fn is_tls(source: &io::Error) -> bool {
    if let Some(inner) = source.get_ref() {
        return inner.is::<rustls::Error>();
    }
    false
}

fn tls_failure() -> ProviderError {
    ProviderError::new(
        ErrorKind::Unreachable,
        "the TLS handshake failed: the certificate of the endpoint is not trusted or the protocol does not match",
    )
}

fn map_error(error: &ureq::Error) -> ProviderError {
    use io::ErrorKind as Io;
    match error {
        ureq::Error::Timeout(_) => {
            ProviderError::new(ErrorKind::Timeout, "the endpoint did not answer in time")
        }
        ureq::Error::HostNotFound => ProviderError::new(
            ErrorKind::Unreachable,
            "the host name of the endpoint was not found",
        ),
        ureq::Error::ConnectionFailed => {
            ProviderError::new(ErrorKind::Unreachable, "the connection to the endpoint failed")
        }
        ureq::Error::BodyExceedsLimit(limit) => ProviderError::new(
            ErrorKind::ResponseTooLarge,
            format!("the reply is larger than the limit of {limit} bytes"),
        ),
        ureq::Error::Io(source) if is_tls(source) => tls_failure(),
        ureq::Error::Io(source) => match source.kind() {
            Io::TimedOut | Io::WouldBlock => {
                ProviderError::new(ErrorKind::Timeout, "the endpoint did not answer in time")
            }
            Io::ConnectionRefused => {
                ProviderError::new(ErrorKind::Unreachable, "the endpoint refused the connection")
            }
            _ => ProviderError::new(
                ErrorKind::Unreachable,
                "the connection to the endpoint was lost before a reply arrived",
            ),
        },
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) | ureq::Error::Pem(_) => tls_failure(),
        ureq::Error::Protocol(_) => ProviderError::new(
            ErrorKind::InvalidResponse,
            "the endpoint did not answer with valid HTTP",
        ),
        ureq::Error::TooManyRedirects | ureq::Error::RedirectFailed => ProviderError::new(
            ErrorKind::InvalidResponse,
            "the endpoint asked for a redirect and redirects are not followed",
        ),
        ureq::Error::BadUri(_) | ureq::Error::Http(_) | ureq::Error::InvalidProxyUrl => {
            ProviderError::new(
                ErrorKind::Misconfigured,
                "the endpoint URL or a header is not valid",
            )
        }
        _ => ProviderError::new(ErrorKind::InvalidResponse, "the request failed"),
    }
}
