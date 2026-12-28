use std::time::Instant;

use serde_json::json;
use sysora_provider::{
    CallOptions, Cleared, ErrorKind, Fact, Health, ModelCapabilities, Provider, ProviderError,
    Response, Sink,
};
use sysora_provider_http::{HttpClient, Request, join, resolve_optional};
use sysora_secret::{Redactor, Resolver, Secret};

use crate::config::OllamaConfig;
use crate::ids::IdSource;
use crate::stream::Pump;
use crate::wire::{chat_body, completion, lists_model, shown};

#[derive(Debug)]
pub struct OllamaProvider {
    config: OllamaConfig,
    base: String,
    resolver: Resolver,
    client: HttpClient,
    ids: IdSource,
}

impl OllamaProvider {
    pub fn new(config: OllamaConfig, resolver: Resolver) -> Result<Self, ProviderError> {
        config.validate()?;
        let base = config.endpoint.trim_end_matches('/').to_owned();
        Ok(Self { config, base, resolver, client: HttpClient::new(), ids: IdSource::default() })
    }

    fn key(&self) -> Result<Option<Secret>, ProviderError> {
        resolve_optional(&self.resolver, self.config.key.as_ref())
    }

    fn body(&self, call: &Cleared<'_>, stream: bool) -> Result<Vec<u8>, ProviderError> {
        let value = chat_body(call.request(), call.model(), self.config.num_ctx, stream)?;
        serde_json::to_vec(&value)
            .map_err(|_| ProviderError::new(ErrorKind::BadRequest, "the request cannot be encoded"))
    }
}

impl Provider for OllamaProvider {
    fn kind(&self) -> &'static str {
        "ollama"
    }

    fn health(&self, model: &str, options: &CallOptions) -> Result<Health, ProviderError> {
        let started = Instant::now();
        let key = self.key()?;
        let url = join(&self.base, "/api/tags");
        let mut request =
            Request::get(&url, options.timeout, options.max_response_bytes, &options.cancel);
        if let Some(secret) = &key {
            request = request.bearer(secret);
        }
        let reply = self.client.send(&request)?;
        let available = lists_model(&reply, model)?;
        let latency_millis = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        Ok(Health { latency_millis, model_available: Some(available) })
    }

    fn discover(
        &self,
        model: &str,
        options: &CallOptions,
    ) -> Result<ModelCapabilities, ProviderError> {
        let key = self.key()?;
        let url = join(&self.base, "/api/show");
        let body = serde_json::to_vec(&json!({"model": model})).map_err(|_| {
            ProviderError::new(ErrorKind::BadRequest, "the request cannot be encoded")
        })?;
        let mut request = Request::post_json(
            &url,
            &body,
            options.timeout,
            options.max_response_bytes,
            &options.cancel,
        );
        if let Some(secret) = &key {
            request = request.bearer(secret);
        }
        let facts = shown(&self.client.send(&request)?)?;
        Ok(ModelCapabilities {
            context_window: facts.num_ctx.map_or(Fact::Unknown, Fact::Discovered),
            tool_calling: facts.tools.map_or(Fact::Unknown, Fact::Discovered),
            vision: facts.vision.map_or(Fact::Unknown, Fact::Discovered),
            ..ModelCapabilities::default()
        })
    }

    fn complete(
        &self,
        call: &Cleared<'_>,
        options: &CallOptions,
    ) -> Result<Response, ProviderError> {
        let body = self.body(call, false)?;
        let key = self.key()?;
        let url = join(&self.base, "/api/chat");
        let mut request = Request::post_json(
            &url,
            &body,
            options.timeout,
            options.max_response_bytes,
            &options.cancel,
        );
        if let Some(secret) = &key {
            request = request.bearer(secret);
        }
        completion(&self.client.send(&request)?, &self.ids)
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
        let body = self.body(call, true)?;
        let key = self.key()?;
        let url = join(&self.base, "/api/chat");
        let mut request = Request::post_json(
            &url,
            &body,
            options.timeout,
            options.max_response_bytes,
            &options.cancel,
        );
        if let Some(secret) = &key {
            request = request.bearer(secret);
        }
        let mut redactor = Redactor::new();
        if let Some(secret) = &key {
            redactor.watch(secret);
        }
        let mut pump = Pump::new(options.max_response_bytes, self.ids.clone());
        self.client.stream_lines(&request, &mut |line| pump.line(line, &mut *sink))?;
        pump.end().map_err(|error| error.redacted(&redactor))
    }
}
