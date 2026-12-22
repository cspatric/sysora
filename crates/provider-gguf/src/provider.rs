use sysora_provider::{
    CallOptions, Cleared, Health, ModelCapabilities, Provider, ProviderError, Response, Sink,
};
use sysora_secret::Resolver;

use crate::config::GgufConfig;
use crate::supervisor::Supervisor;

#[derive(Debug)]
pub struct GgufProvider {
    supervisor: Supervisor,
}

impl GgufProvider {
    pub fn new(config: GgufConfig, resolver: Resolver) -> Result<Self, ProviderError> {
        Ok(Self { supervisor: Supervisor::new(config, resolver)? })
    }

    pub fn config(&self) -> &GgufConfig {
        self.supervisor.config()
    }

    pub fn pid(&self) -> Option<u32> {
        self.supervisor.pid()
    }

    pub fn starts(&self) -> u32 {
        self.supervisor.starts()
    }

    pub fn stop(&self) {
        self.supervisor.stop();
    }
}

impl Provider for GgufProvider {
    fn kind(&self) -> &'static str {
        "gguf"
    }

    fn health(&self, model: &str, options: &CallOptions) -> Result<Health, ProviderError> {
        self.supervisor.acquire(&options.cancel)?.health(model, options)
    }

    fn discover(
        &self,
        model: &str,
        options: &CallOptions,
    ) -> Result<ModelCapabilities, ProviderError> {
        self.supervisor.acquire(&options.cancel)?.discover(model, options)
    }

    fn complete(
        &self,
        call: &Cleared<'_>,
        options: &CallOptions,
    ) -> Result<Response, ProviderError> {
        self.supervisor.acquire(&options.cancel)?.complete(call, options)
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
        self.supervisor.acquire(&options.cancel)?.stream(call, options, sink)
    }
}
