use std::time::Instant;

use sysora_provider::{
    CallOptions, Cleared, ErrorKind, Fact, Health, ModelCapabilities, Provider, ProviderError,
    Response, Sink,
};
use sysora_provider_http::{HttpClient, Request, encode_segment, join, resolve_secret};
use sysora_secret::{Redactor, Resolver, Secret};

use crate::config::AnthropicConfig;
use crate::stream::Pump;
use crate::wire::{completion, messages_body, model_limits};

#[derive(Debug)]
pub struct AnthropicProvider {
    config: AnthropicConfig,
    base: String,
    resolver: Resolver,
    client: HttpClient,
}

impl AnthropicProvider {
    pub fn new(config: AnthropicConfig, resolver: Resolver) -> Result<Self, ProviderError> {
        config.validate()?;
        let base = config.endpoint.trim_end_matches('/').to_owned();
        Ok(Self { config, base, resolver, client: HttpClient::new() })
    }

    fn key(&self) -> Result<Secret, ProviderError> {
        resolve_secret(&self.resolver, &self.config.key)
    }

    fn body(call: &Cleared<'_>, stream: bool) -> Result<Vec<u8>, ProviderError> {
        let value = messages_body(call.request(), call.model(), stream)?;
        serde_json::to_vec(&value)
            .map_err(|_| ProviderError::new(ErrorKind::BadRequest, "the request cannot be encoded"))
    }

    fn model_request<'a>(
        &'a self,
        url: &'a str,
        key: &'a Secret,
        options: &'a CallOptions,
    ) -> Request<'a> {
        Request::get(url, options.timeout, options.max_response_bytes, &options.cancel)
            .secret_header("x-api-key", key)
            .header("anthropic-version", &self.config.version)
    }

    fn message_request<'a>(
        &'a self,
        url: &'a str,
        body: &'a [u8],
        key: &'a Secret,
        options: &'a CallOptions,
    ) -> Request<'a> {
        Request::post_json(url, body, options.timeout, options.max_response_bytes, &options.cancel)
            .secret_header("x-api-key", key)
            .header("anthropic-version", &self.config.version)
    }
}

impl Provider for AnthropicProvider {
    fn kind(&self) -> &'static str {
        "anthropic"
    }

    fn health(&self, model: &str, options: &CallOptions) -> Result<Health, ProviderError> {
        let started = Instant::now();
        let key = self.key()?;
        let url = join(&self.base, &format!("/v1/models/{}", encode_segment(model)));
        let available = match self.client.send(&self.model_request(&url, &key, options)) {
            Ok(_) => true,
            Err(error) if error.kind() == ErrorKind::NotFound => false,
            Err(error) => return Err(error),
        };
        let latency_millis = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        Ok(Health { latency_millis, model_available: Some(available) })
    }

    fn discover(
        &self,
        model: &str,
        options: &CallOptions,
    ) -> Result<ModelCapabilities, ProviderError> {
        let key = self.key()?;
        let url = join(&self.base, &format!("/v1/models/{}", encode_segment(model)));
        let limits = model_limits(&self.client.send(&self.model_request(&url, &key, options))?)?;
        Ok(ModelCapabilities {
            context_window: limits.context_window.map_or(Fact::Unknown, Fact::Discovered),
            max_output_tokens: limits.max_output_tokens.map_or(Fact::Unknown, Fact::Discovered),
            ..ModelCapabilities::default()
        })
    }

    fn complete(
        &self,
        call: &Cleared<'_>,
        options: &CallOptions,
    ) -> Result<Response, ProviderError> {
        let body = Self::body(call, false)?;
        let key = self.key()?;
        let url = join(&self.base, "/v1/messages");
        completion(&self.client.send(&self.message_request(&url, &body, &key, options))?)
    }

    fn can_stream(&self) -> bool {
        true
    }

    fn stream(
        &self,
        call: &Cleared<'_>,
        options: &CallOptions,
        sink: Sink<'_>,
    ) -> Result<Response, ProviderError> {
        let body = Self::body(call, true)?;
        let key = self.key()?;
        let url = join(&self.base, "/v1/messages");
        let request =
            self.message_request(&url, &body, &key, options).header("accept", "text/event-stream");
        let mut redactor = Redactor::new();
        redactor.watch(&key);
        let mut pump = Pump::new(options.max_response_bytes);
        self.client.stream_lines(&request, &mut |line| pump.line(line, &mut *sink))?;
        pump.end(sink).map_err(|error| error.redacted(&redactor))
    }
}
