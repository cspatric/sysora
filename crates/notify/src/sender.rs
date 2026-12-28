use std::sync::Arc;

use sysora_provider::{Cancel, ErrorKind, ProviderError};
use sysora_provider_http::{HttpClient, Request, resolve_optional};
use sysora_redact::{EgressPolicy, Redactor};
use sysora_secret::{Resolver, Secret, SecretRef};

use crate::error::NotifyError;
use crate::render::{limited, with_routing_key};
use crate::settings::{ChannelKind, ChannelSettings, check_destination, policy_of};

pub const MAX_REPLY_BYTES: usize = 16 * 1024;
const ERROR_CHARS: usize = 300;
const MIN_WATCHED_SEGMENT: usize = 6;

pub(crate) struct Context {
    pub client: HttpClient,
    pub resolver: Resolver,
    pub redactor: Redactor,
}

pub(crate) struct Sender {
    settings: ChannelSettings,
    policy: EgressPolicy,
    context: Arc<Context>,
    cancel: Cancel,
}

fn refused(message: &'static str) -> ProviderError {
    ProviderError::new(ErrorKind::EgressRefused, message)
}

fn url_fragments(url: &str) -> Vec<Secret> {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let path = rest.find('/').map_or("", |at| &rest[at..]);
    let mut fragments = Vec::new();
    if path.len() > 1 {
        fragments.push(Secret::from_text(path));
    }
    fragments.extend(
        path.split('/')
            .filter(|segment| segment.len() >= MIN_WATCHED_SEGMENT)
            .map(Secret::from_text),
    );
    fragments
}

impl Sender {
    pub(crate) fn new(
        settings: ChannelSettings,
        context: Arc<Context>,
    ) -> Result<Self, NotifyError> {
        let policy = policy_of(&settings.allow).map_err(|error| {
            NotifyError::Settings(format!("channel `{}`: {error}", settings.name))
        })?;
        Ok(Self { settings, policy, context, cancel: Cancel::new() })
    }

    pub(crate) fn settings(&self) -> &ChannelSettings {
        &self.settings
    }

    pub(crate) fn cancel(&self) {
        self.cancel.cancel();
    }

    fn secret(&self, reference: Option<&SecretRef>) -> Result<Option<Secret>, ProviderError> {
        resolve_optional(&self.context.resolver, reference)
    }

    pub(crate) fn send(&self, body: &[u8]) -> Result<u16, ProviderError> {
        let settings = &self.settings;
        let url_secret = self.secret(settings.url_ref.as_ref())?;
        let url = match (&settings.url, &url_secret) {
            (Some(url), _) => url.as_str(),
            (None, Some(secret)) => secret.expose_text().ok_or_else(|| {
                ProviderError::new(ErrorKind::Credential, "the webhook URL is not valid text")
            })?,
            (None, None) => {
                return Err(ProviderError::new(ErrorKind::Misconfigured, "the channel has no URL"));
            }
        };
        check_destination(url, &self.policy).map_err(refused)?;
        let token = self.secret(settings.token_ref.as_ref())?;
        let routing = self.secret(settings.routing_key_ref.as_ref())?;
        let composed;
        let payload: &[u8] = if settings.kind == ChannelKind::Pagerduty {
            composed = with_routing_key(body, routing.as_ref());
            &composed
        } else {
            body
        };
        let fragments = if url_secret.is_some() { url_fragments(url) } else { Vec::new() };
        let mut request =
            Request::post_json(url, payload, settings.timeout, MAX_REPLY_BYTES, &self.cancel);
        if let Some(token) = &token {
            request = request.bearer(token);
        }
        if let Some(secret) = &url_secret {
            request = request.watch(secret);
        }
        for fragment in &fragments {
            request = request.watch(fragment);
        }
        if let Some(key) = &routing {
            request = request.watch(key);
        }
        self.context.client.send(&request).map(|response| response.status)
    }

    pub(crate) fn describe(&self, error: &ProviderError) -> String {
        let message = self.context.redactor.redact(error.message());
        format!("{}: {}", error.kind(), limited(&message.text, ERROR_CHARS))
    }

    pub(crate) fn redactor(&self) -> &Redactor {
        &self.context.redactor
    }
}
