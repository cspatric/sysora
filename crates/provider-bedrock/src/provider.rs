use std::fmt;
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use sysora_provider::{
    CallOptions, Cleared, ErrorKind, Health, ModelCapabilities, Provider, ProviderError, Response,
};
use sysora_provider_http::{
    HttpClient, Request, Response as HttpResponse, encode_segment, host_header, join,
    resolve_secret,
};
use sysora_secret::{Resolver, Secret};

use crate::config::{BedrockConfig, SERVICE};
use crate::sigv4::{self, Input};
use crate::wire::{completion, converse_body, health_body};

const CONTENT_TYPE: &str = "application/json";

#[derive(Clone)]
struct Clock(Arc<dyn Fn() -> Option<u64> + Send + Sync>);

impl fmt::Debug for Clock {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Clock")
    }
}

struct Credentials {
    key_id: Secret,
    secret: Secret,
    token: Option<Secret>,
}

#[derive(Debug)]
pub struct BedrockProvider {
    config: BedrockConfig,
    base: String,
    host: String,
    resolver: Resolver,
    client: HttpClient,
    clock: Clock,
}

fn system_clock() -> Option<u64> {
    SystemTime::now().duration_since(UNIX_EPOCH).ok().map(|elapsed| elapsed.as_secs())
}

fn credential_error(message: &str) -> ProviderError {
    ProviderError::new(ErrorKind::Credential, message)
}

fn valid_key_id(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 128
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

impl BedrockProvider {
    pub fn new(config: BedrockConfig, resolver: Resolver) -> Result<Self, ProviderError> {
        config.validate()?;
        let base = config.endpoint().trim_end_matches('/').to_owned();
        let host = host_header(&base)?;
        Ok(Self {
            config,
            base,
            host,
            resolver,
            client: HttpClient::new(),
            clock: Clock(Arc::new(system_clock)),
        })
    }

    #[must_use]
    pub fn with_clock(mut self, clock: impl Fn() -> Option<u64> + Send + Sync + 'static) -> Self {
        self.clock = Clock(Arc::new(clock));
        self
    }

    fn credentials(&self) -> Result<Credentials, ProviderError> {
        let key_id = resolve_secret(&self.resolver, &self.config.access_key_id)?;
        let secret = resolve_secret(&self.resolver, &self.config.secret_access_key)?;
        let token = self
            .config
            .session_token
            .as_ref()
            .map(|reference| resolve_secret(&self.resolver, reference))
            .transpose()?;
        if !key_id.expose_text().is_some_and(valid_key_id) {
            return Err(credential_error(
                "the access key id is not what an access key id looks like",
            ));
        }
        if token.as_ref().is_some_and(|token| token.expose_text().is_none()) {
            return Err(credential_error("the session token is not text"));
        }
        Ok(Credentials { key_id, secret, token })
    }

    fn post(
        &self,
        model: &str,
        body: &[u8],
        options: &CallOptions,
    ) -> Result<HttpResponse, ProviderError> {
        let credentials = self.credentials()?;
        let now = (self.clock.0)().ok_or_else(|| {
            ProviderError::new(ErrorKind::Misconfigured, "the system clock is before 1970")
        })?;
        let path = format!("/model/{}/converse", encode_segment(model));
        let token_text = credentials.token.as_ref().and_then(Secret::expose_text);
        let mut headers = vec![("content-type", CONTENT_TYPE), ("host", self.host.as_str())];
        if let Some(token) = token_text {
            headers.push(("x-amz-security-token", token));
        }
        let signed = sigv4::sign(&Input {
            method: "POST",
            path: &path,
            query: "",
            headers: &headers,
            payload: body,
            region: &self.config.region,
            service: SERVICE,
            access_key_id: credentials.key_id.expose_text().unwrap_or_default(),
            secret_access_key: credentials.secret.expose_bytes(),
            unix_seconds: now,
        })?;
        let authorization = Secret::from_text(&signed.authorization);
        let url = join(&self.base, &path);
        let mut request = Request::post_json(
            &url,
            body,
            options.timeout,
            options.max_response_bytes,
            &options.cancel,
        )
        .header("host", &self.host)
        .header("x-amz-date", &signed.amz_date)
        .secret_header("authorization", &authorization)
        .watch(&credentials.key_id)
        .watch(&credentials.secret);
        if let Some(token) = &credentials.token {
            request = request.secret_header("x-amz-security-token", token);
        }
        self.client.send(&request)
    }
}

impl Provider for BedrockProvider {
    fn kind(&self) -> &'static str {
        "bedrock"
    }

    fn health(&self, model: &str, options: &CallOptions) -> Result<Health, ProviderError> {
        let started = Instant::now();
        let body = serde_json::to_vec(&health_body()).map_err(|_| {
            ProviderError::new(ErrorKind::BadRequest, "the probe cannot be encoded")
        })?;
        let available = match self.post(model, &body, options) {
            Ok(_) => None,
            Err(error) if error.kind() == ErrorKind::BadRequest => None,
            Err(error) if error.kind() == ErrorKind::NotFound => Some(false),
            Err(error) => return Err(error),
        };
        let latency_millis = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        Ok(Health { latency_millis, model_available: available })
    }

    fn discover(
        &self,
        _model: &str,
        _options: &CallOptions,
    ) -> Result<ModelCapabilities, ProviderError> {
        Ok(ModelCapabilities::default())
    }

    fn complete(
        &self,
        call: &Cleared<'_>,
        options: &CallOptions,
    ) -> Result<Response, ProviderError> {
        let value = converse_body(call.request())?;
        let body = serde_json::to_vec(&value).map_err(|_| {
            ProviderError::new(ErrorKind::BadRequest, "the request cannot be encoded")
        })?;
        completion(&self.post(call.model(), &body, options)?)
    }
}
