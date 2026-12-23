use std::sync::{Mutex, PoisonError};

use crate::capability::ModelCapabilities;
use crate::error::{ErrorKind, ProviderError};
use crate::message::Request;

pub const BYTES_PER_TOKEN: usize = 3;
pub const TOKENS_PER_MESSAGE: usize = 4;
pub const DEFAULT_OUTPUT_TOKENS: u32 = 1024;
pub const MINIMUM_OUTPUT_TOKENS: u32 = 64;

pub fn estimate_text_tokens(bytes: usize) -> u64 {
    u64::try_from(bytes.div_ceil(BYTES_PER_TOKEN)).unwrap_or(u64::MAX)
}

pub fn estimate_tokens(request: &Request) -> u32 {
    let content = request.content_bytes().div_ceil(BYTES_PER_TOKEN);
    let framing = request.messages.len().saturating_mul(TOKENS_PER_MESSAGE);
    u32::try_from(content.saturating_add(framing)).unwrap_or(u32::MAX)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Budget {
    pub max_input_tokens: Option<u32>,
    pub max_output_tokens: Option<u32>,
    pub session_tokens: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Allowance {
    pub estimated_input: u32,
    pub max_output: u32,
}

impl Allowance {
    pub fn reserved(&self) -> u64 {
        u64::from(self.estimated_input) + u64::from(self.max_output)
    }
}

impl Budget {
    pub fn check(
        &self,
        request: &Request,
        capabilities: &ModelCapabilities,
    ) -> Result<Allowance, ProviderError> {
        let estimated = estimate_tokens(request);
        if let Some(limit) = self.max_input_tokens
            && estimated > limit
        {
            return Err(ProviderError::new(
                ErrorKind::BudgetExceeded,
                format!(
                    "the request needs about {estimated} input tokens and the budget allows {limit}"
                ),
            ));
        }
        let mut max_output = [
            request.max_output_tokens,
            self.max_output_tokens,
            capabilities.max_output_tokens.value(),
        ]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(DEFAULT_OUTPUT_TOKENS);
        let Some(window) = capabilities.context_window.value() else {
            return Err(ProviderError::new(
                ErrorKind::Misconfigured,
                "the context window of the model is unknown: declare it as `context_window` in the capabilities of the provider",
            ));
        };
        let room = window.saturating_sub(estimated);
        if room < MINIMUM_OUTPUT_TOKENS.min(max_output) {
            return Err(ProviderError::new(
                ErrorKind::ContextExceeded,
                format!(
                    "the request needs about {estimated} input tokens and the context window is {window}"
                ),
            ));
        }
        max_output = max_output.min(room);
        Ok(Allowance { estimated_input: estimated, max_output })
    }
}

#[derive(Debug)]
pub struct SessionMeter {
    limit: Option<u64>,
    used: Mutex<u64>,
}

#[derive(Debug)]
pub struct Reservation<'a> {
    meter: &'a SessionMeter,
    reserved: u64,
    settled: bool,
}

impl SessionMeter {
    pub fn new(limit: Option<u64>) -> Self {
        Self { limit, used: Mutex::new(0) }
    }

    pub fn limit(&self) -> Option<u64> {
        self.limit
    }

    pub fn used(&self) -> u64 {
        *self.used.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn reserve(&self, tokens: u64) -> Result<Reservation<'_>, ProviderError> {
        let mut used = self.used.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(limit) = self.limit
            && used.saturating_add(tokens) > limit
        {
            return Err(ProviderError::new(
                ErrorKind::BudgetExceeded,
                format!(
                    "the session budget of {limit} tokens has {} left and this request may use {tokens}",
                    limit.saturating_sub(*used)
                ),
            ));
        }
        *used = used.saturating_add(tokens);
        Ok(Reservation { meter: self, reserved: tokens, settled: false })
    }

    fn adjust(&self, reserved: u64, actual: u64) {
        let mut used = self.used.lock().unwrap_or_else(PoisonError::into_inner);
        *used = used.saturating_sub(reserved).saturating_add(actual);
    }
}

impl Reservation<'_> {
    pub fn settle(mut self, actual: u64) {
        self.meter.adjust(self.reserved, actual);
        self.settled = true;
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if !self.settled {
            self.meter.adjust(self.reserved, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{
        Allowance, Budget, DEFAULT_OUTPUT_TOKENS, SessionMeter, estimate_text_tokens,
        estimate_tokens,
    };
    use crate::capability::{DeclaredCapabilities, ModelCapabilities};
    use crate::class::Sensitivity;
    use crate::error::ErrorKind;
    use crate::message::{Message, Request};

    fn request(text: &str) -> Request {
        Request::new(vec![Message::user(text, Sensitivity::Aggregate)])
    }

    fn window(tokens: u32) -> ModelCapabilities {
        ModelCapabilities::from_declared(DeclaredCapabilities {
            context_window: Some(tokens),
            ..DeclaredCapabilities::default()
        })
    }

    #[test]
    fn the_estimate_grows_with_the_content_and_never_undercounts_plain_text() {
        let short = estimate_tokens(&request("hello"));
        let long = estimate_tokens(&request(&"hello ".repeat(100)));
        assert!(long > short);
        assert_eq!(estimate_text_tokens(0), 0);
        assert_eq!(estimate_text_tokens(1), 1);
        assert_eq!(estimate_text_tokens(9), 3);
        assert!(estimate_tokens(&request(&"word ".repeat(1000))) >= 1000);
    }

    #[test]
    fn an_unknown_context_window_refuses_and_names_the_setting() {
        let error =
            Budget::default().check(&request("hi"), &ModelCapabilities::default()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Misconfigured);
        assert!(error.message().contains("context_window"), "{error}");
    }

    #[test]
    fn the_output_limit_is_the_smallest_of_the_request_the_budget_and_the_model() {
        let mut capabilities = window(100_000);
        capabilities.max_output_tokens = crate::capability::Fact::Declared(2000);
        let budget = Budget { max_output_tokens: Some(1500), ..Budget::default() };
        let mut asked = request("hi");
        asked.max_output_tokens = Some(4000);
        assert_eq!(budget.check(&asked, &capabilities).unwrap().max_output, 1500);
        asked.max_output_tokens = Some(300);
        assert_eq!(budget.check(&asked, &capabilities).unwrap().max_output, 300);
        assert_eq!(
            Budget::default().check(&request("hi"), &capabilities).unwrap().max_output,
            2000
        );
        assert_eq!(
            Budget::default().check(&request("hi"), &window(100_000)).unwrap().max_output,
            DEFAULT_OUTPUT_TOKENS
        );
    }

    #[test]
    fn the_input_budget_is_enforced_before_anything_is_sent() {
        let budget = Budget { max_input_tokens: Some(10), ..Budget::default() };
        let error = budget.check(&request(&"x".repeat(300)), &window(100_000)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::BudgetExceeded);
        assert!(budget.check(&request("tiny"), &window(100_000)).is_ok());
    }

    #[test]
    fn the_output_shrinks_to_what_is_left_of_the_context_window() {
        let allowance =
            Budget::default().check(&request(&"x".repeat(3000)), &window(1500)).unwrap();
        assert!(allowance.max_output < DEFAULT_OUTPUT_TOKENS);
        assert_eq!(allowance.estimated_input + allowance.max_output, 1500);
    }

    #[test]
    fn a_request_that_leaves_no_room_for_an_answer_is_refused() {
        let error =
            Budget::default().check(&request(&"x".repeat(6000)), &window(2000)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ContextExceeded);
        let tight =
            Budget::default().check(&request(&"x".repeat(5800)), &window(2000)).unwrap_err();
        assert_eq!(tight.kind(), ErrorKind::ContextExceeded);
    }

    #[test]
    fn a_small_output_request_only_needs_the_room_it_asks_for() {
        let mut asked = request(&"x".repeat(5700));
        asked.max_output_tokens = Some(20);
        let allowance = Budget::default().check(&asked, &window(1930)).unwrap();
        assert_eq!(allowance.max_output, 20);
    }

    #[test]
    fn the_session_meter_refuses_what_would_pass_the_limit_and_releases_on_failure() {
        let meter = SessionMeter::new(Some(100));
        let first = meter.reserve(60).unwrap();
        assert_eq!(meter.used(), 60);
        assert_eq!(meter.reserve(50).unwrap_err().kind(), ErrorKind::BudgetExceeded);
        drop(first);
        assert_eq!(meter.used(), 0);
        let second = meter.reserve(60).unwrap();
        second.settle(25);
        assert_eq!(meter.used(), 25);
        assert!(meter.reserve(75).is_ok());
        assert_eq!(meter.limit(), Some(100));
    }

    #[test]
    fn without_a_limit_the_meter_only_counts() {
        let meter = SessionMeter::new(None);
        meter.reserve(1_000_000).unwrap().settle(7);
        assert_eq!(meter.used(), 7);
    }

    #[test]
    fn concurrent_reservations_never_pass_the_limit() {
        let meter = Arc::new(SessionMeter::new(Some(100)));
        let handles: Vec<_> = (0..16)
            .map(|_| {
                let meter = Arc::clone(&meter);
                std::thread::spawn(move || {
                    meter.reserve(10).map(|reservation| reservation.settle(10)).is_ok()
                })
            })
            .collect();
        let granted =
            handles.into_iter().map(|handle| handle.join().unwrap()).filter(|ok| *ok).count();
        assert_eq!(granted, 10);
        assert_eq!(meter.used(), 100);
    }

    #[test]
    fn the_reserved_amount_is_input_plus_output() {
        assert_eq!(Allowance { estimated_input: 7, max_output: 5 }.reserved(), 12);
    }
}
