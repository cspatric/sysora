pub(crate) mod auth;
pub(crate) mod entropy;
pub(crate) mod jwt;
pub(crate) mod keyed;
pub(crate) mod network;
pub(crate) mod pem;
pub(crate) mod prefix;
pub(crate) mod url;

use crate::spans::{Span, Spans};

#[derive(Clone, Debug)]
pub(crate) struct Plan {
    pub(crate) secrets: bool,
    pub(crate) entropy: Option<entropy::Entropy>,
    pub(crate) addresses: bool,
    pub(crate) emails: bool,
    pub(crate) keys: keyed::Keys,
}

pub(crate) struct Found {
    pub(crate) spans: Vec<Span>,
    pub(crate) open_key: Option<usize>,
}

pub(crate) fn run(text: &str, plan: &Plan) -> Found {
    let mut spans = Spans::default();
    let mut claimed = Vec::new();
    let mut open_key = None;
    if plan.secrets {
        open_key = pem::scan(text, &mut spans);
        prefix::scan(text, &mut spans);
        jwt::scan(text, &mut spans);
        auth::scan(text, &mut spans);
        url::scan(text, &mut spans, &mut claimed);
        keyed::scan(text, &plan.keys, &mut spans);
        if let Some(settings) = &plan.entropy {
            entropy::scan(text, settings, &mut spans);
        }
    }
    if plan.emails {
        network::emails(text, &claimed, &mut spans);
    }
    if plan.addresses {
        network::addresses(text, &mut spans);
    }
    Found { spans: spans.merged(), open_key }
}
