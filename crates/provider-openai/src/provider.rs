use std::time::Instant;

use sysora_provider::{
    CallOptions, Cleared, ErrorKind, Fact, Health, ModelCapabilities, Provider, ProviderError,
    Response, Sink,
};
use sysora_provider_http::{HttpClient, Request, join, resolve_optional};
use sysora_secret::{Redactor, Resolver, Secret};

use crate::config::OpenAiConfig;
use crate::stream::Pump;
use crate::wire::{WireModel, chat_body, completion, models};

#[derive(Debug)]
pub struct OpenAiProvider {
    config: OpenAiConfig,
    base: String,
    resolver: Resolver,
    client: HttpClient,
}

impl OpenAiProvider {
    pub fn new(config: OpenAiConfig, resolver: Resolver) -> Result<Self, ProviderError> {
        config.validate()?;
        let base = config.endpoint.trim_end_matches('/').to_owned();
        Ok(Self { config, base, resolver, client: HttpClient::new() })
    }

    fn key(&self) -> Result<Option<Secret>, ProviderError> {
        resolve_optional(&self.resolver, self.config.key.as_ref())
    }

    fn catalogue(&self, options: &CallOptions) -> Result<Vec<WireModel>, ProviderError> {
        let key = self.key()?;
        let url = join(&self.base, "/models");
        let mut request =
            Request::get(&url, options.timeout, options.max_response_bytes, &options.cancel);
        if let Some(secret) = &key {
            request = request.bearer(secret);
        }
        models(&self.client.send(&request)?)
    }

    fn body(
        call: &Cleared<'_>,
        config: &OpenAiConfig,
        stream: bool,
    ) -> Result<Vec<u8>, ProviderError> {
        serde_json::to_vec(&chat_body(call.request(), call.model(), config.token_field, stream))
            .map_err(|_| ProviderError::new(ErrorKind::BadRequest, "the request cannot be encoded"))
    }
}

fn not_listed(error: &ProviderError) -> bool {
    matches!(error.status(), Some(404 | 405 | 501))
}

impl Provider for OpenAiProvider {
    fn kind(&self) -> &'static str {
        "openai"
    }

    fn health(&self, model: &str, options: &CallOptions) -> Result<Health, ProviderError> {
        let started = Instant::now();
        let available = match self.catalogue(options) {
            Ok(list) => Some(list.iter().any(|entry| entry.id == model)),
            Err(error) if not_listed(&error) => None,
            Err(error) => return Err(error),
        };
        let latency_millis = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        Ok(Health { latency_millis, model_available: available })
    }

    fn discover(
        &self,
        model: &str,
        options: &CallOptions,
    ) -> Result<ModelCapabilities, ProviderError> {
        let list = match self.catalogue(options) {
            Ok(list) => list,
            Err(error) if not_listed(&error) => return Ok(ModelCapabilities::default()),
            Err(error) => return Err(error),
        };
        let window =
            list.iter().find(|entry| entry.id == model).and_then(|entry| entry.max_model_len);
        Ok(ModelCapabilities {
            context_window: window.map_or(Fact::Unknown, Fact::Discovered),
            ..ModelCapabilities::default()
        })
    }

    fn complete(
        &self,
        call: &Cleared<'_>,
        options: &CallOptions,
    ) -> Result<Response, ProviderError> {
        let body = Self::body(call, &self.config, false)?;
        let key = self.key()?;
        let url = join(&self.base, "/chat/completions");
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
        completion(&self.client.send(&request)?)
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
        let body = Self::body(call, &self.config, true)?;
        let key = self.key()?;
        let url = join(&self.base, "/chat/completions");
        let mut request = Request::post_json(
            &url,
            &body,
            options.timeout,
            options.max_response_bytes,
            &options.cancel,
        )
        .header("accept", "text/event-stream");
        if let Some(secret) = &key {
            request = request.bearer(secret);
        }
        let mut redactor = Redactor::new();
        if let Some(secret) = &key {
            redactor.watch(secret);
        }
        let mut pump = Pump::new(options.max_response_bytes);
        self.client.stream_lines(&request, &mut |line| pump.line(line, &mut *sink))?;
        pump.end(sink).map_err(|error| error.redacted(&redactor))
    }
}
