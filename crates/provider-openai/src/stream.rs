use std::collections::BTreeSet;
use std::ops::ControlFlow;

use serde::Deserialize;
use sysora_provider::{
    ErrorKind, ProviderError, Response, Sink, StreamAssembler, StreamEvent, Usage, snippet,
};
use sysora_provider_http::SseDecoder;

use crate::wire::{WireUsage, finish_reason, invalid};

const DONE: &str = "[DONE]";
const ERROR_SNIPPET: usize = 200;

#[derive(Debug, Deserialize)]
struct Chunk {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    choices: Vec<ChunkChoice>,
    #[serde(default)]
    usage: Option<WireUsage>,
    #[serde(default)]
    error: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct ChunkChoice {
    #[serde(default)]
    delta: Delta,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct Delta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<DeltaCall>>,
}

#[derive(Debug, Deserialize)]
struct DeltaCall {
    #[serde(default)]
    index: Option<usize>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<DeltaFunction>,
}

#[derive(Debug, Deserialize)]
struct DeltaFunction {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    More,
    Done,
}

#[derive(Debug)]
pub struct StreamState {
    assembler: StreamAssembler,
    started: BTreeSet<usize>,
    finished: bool,
    done: bool,
    model: Option<String>,
}

impl StreamState {
    pub fn new(limit: usize) -> Self {
        Self {
            assembler: StreamAssembler::new(limit),
            started: BTreeSet::new(),
            finished: false,
            done: false,
            model: None,
        }
    }

    pub fn accept(&mut self, data: &str, sink: Sink<'_>) -> Result<Flow, ProviderError> {
        if data.trim() == DONE {
            self.done = true;
            return Ok(Flow::Done);
        }
        let chunk: Chunk = serde_json::from_str(data)
            .map_err(|_| invalid("an event of the stream does not have the documented shape"))?;
        if let Some(error) = chunk.error {
            return Err(stream_error(&error));
        }
        if self.model.is_none() {
            self.model = chunk.model;
        }
        let mut events = Vec::new();
        if let Some(choice) = chunk.choices.into_iter().next() {
            if let Some(text) = choice.delta.content.filter(|text| !text.is_empty()) {
                events.push(StreamEvent::Text(text));
            }
            for (position, call) in
                choice.delta.tool_calls.unwrap_or_default().into_iter().enumerate()
            {
                let index = call.index.unwrap_or(position);
                let (name, arguments) = match call.function {
                    Some(function) => (function.name, function.arguments),
                    None => (None, None),
                };
                if self.started.insert(index) {
                    events.push(StreamEvent::ToolCallStart {
                        index,
                        id: call
                            .id
                            .filter(|id| !id.is_empty())
                            .unwrap_or_else(|| format!("call_{index}")),
                        name: name.unwrap_or_default(),
                    });
                }
                if let Some(fragment) = arguments.filter(|fragment| !fragment.is_empty()) {
                    events.push(StreamEvent::ToolCallArguments { index, fragment });
                }
            }
            if let Some(reason) = choice.finish_reason {
                self.finished = true;
                events.push(StreamEvent::Finish(finish_reason(
                    Some(&reason),
                    !self.started.is_empty(),
                )));
            }
        }
        if let Some(usage) = chunk.usage {
            events.push(StreamEvent::Usage(Usage::from(usage)));
        }
        for event in events {
            self.assembler.push(&event)?;
            if sink(&event) == ControlFlow::Break(()) {
                return Err(ProviderError::new(
                    ErrorKind::Cancelled,
                    "the consumer stopped the stream",
                ));
            }
        }
        Ok(Flow::More)
    }

    pub fn finish(self) -> Result<Response, ProviderError> {
        if !self.finished && !self.done {
            return Err(invalid(
                "the stream ended before the endpoint said that the answer was complete",
            ));
        }
        self.assembler.finish(self.model)
    }
}

#[derive(Debug)]
pub struct Pump {
    state: StreamState,
    decoder: SseDecoder,
    failure: Option<ProviderError>,
    finished: bool,
}

impl Pump {
    pub fn new(limit: usize) -> Self {
        Self {
            state: StreamState::new(limit),
            decoder: SseDecoder::new(),
            failure: None,
            finished: false,
        }
    }

    pub fn line(&mut self, line: &[u8], sink: Sink<'_>) -> ControlFlow<()> {
        match self.decoder.push_line(line) {
            Some(event) => self.event(&event.data, sink),
            None => ControlFlow::Continue(()),
        }
    }

    fn event(&mut self, data: &str, sink: Sink<'_>) -> ControlFlow<()> {
        match self.state.accept(data, sink) {
            Ok(Flow::More) => ControlFlow::Continue(()),
            Ok(Flow::Done) => {
                self.finished = true;
                ControlFlow::Break(())
            }
            Err(error) => {
                self.failure = Some(error);
                ControlFlow::Break(())
            }
        }
    }

    pub fn end(mut self, sink: Sink<'_>) -> Result<Response, ProviderError> {
        if self.failure.is_none()
            && !self.finished
            && let Some(event) = self.decoder.finish()
        {
            let _ = self.event(&event.data, sink);
        }
        match self.failure {
            Some(error) => Err(error),
            None => self.state.finish(),
        }
    }
}

fn stream_error(error: &serde_json::Value) -> ProviderError {
    let message = error
        .get("message")
        .and_then(serde_json::Value::as_str)
        .map(|text| snippet(text.as_bytes(), ERROR_SNIPPET))
        .unwrap_or_default();
    ProviderError::new(
        ErrorKind::Unavailable,
        format!("the endpoint reported an error in the middle of the stream: {message}"),
    )
}

#[cfg(test)]
mod tests {
    use std::ops::ControlFlow;

    use serde_json::json;
    use sysora_provider::{ErrorKind, FinishReason, ProviderError, StreamEvent, Usage};

    use super::{Flow, Pump, StreamState};

    fn try_feed(state: &mut StreamState, data: &str) -> Result<Flow, ProviderError> {
        state.accept(data, &mut |_| ControlFlow::Continue(()))
    }

    fn feed(state: &mut StreamState, data: &str) -> Vec<StreamEvent> {
        let mut seen = Vec::new();
        state
            .accept(data, &mut |event| {
                seen.push(event.clone());
                ControlFlow::Continue(())
            })
            .unwrap();
        seen
    }

    #[test]
    fn text_deltas_usage_and_the_done_marker_make_a_response() {
        let mut state = StreamState::new(1024);
        let events = feed(
            &mut state,
            &json!({"model": "m", "choices": [{"delta": {"role": "assistant", "content": "The disk "}}]}).to_string(),
        );
        assert_eq!(events, [StreamEvent::Text("The disk ".to_owned())]);
        feed(&mut state, &json!({"choices": [{"delta": {"content": "is 91% full."}}]}).to_string());
        let events = feed(
            &mut state,
            &json!({"choices": [{"delta": {}, "finish_reason": "stop"}]}).to_string(),
        );
        assert_eq!(events, [StreamEvent::Finish(FinishReason::Stop)]);
        let events = feed(
            &mut state,
            &json!({"choices": [], "usage": {"prompt_tokens": 11, "completion_tokens": 7}})
                .to_string(),
        );
        assert_eq!(
            events,
            [StreamEvent::Usage(Usage { input_tokens: Some(11), output_tokens: Some(7) })]
        );
        assert_eq!(try_feed(&mut state, "[DONE]").unwrap(), Flow::Done);
        let response = state.finish().unwrap();
        assert_eq!(response.text(), "The disk is 91% full.");
        assert_eq!(response.usage, Usage { input_tokens: Some(11), output_tokens: Some(7) });
        assert_eq!(response.model.as_deref(), Some("m"));
    }

    #[test]
    fn a_tool_call_arrives_in_fragments_and_is_started_once() {
        let mut state = StreamState::new(1024);
        let first = json!({"choices": [{"delta": {"tool_calls": [
            {"index": 0, "id": "call_1", "type": "function", "function": {"name": "lookup_usage", "arguments": ""}}
        ]}}]});
        let events = feed(&mut state, &first.to_string());
        assert_eq!(
            events,
            [StreamEvent::ToolCallStart {
                index: 0,
                id: "call_1".to_owned(),
                name: "lookup_usage".to_owned()
            }]
        );
        for fragment in ["{\"pa", "th\":\"/va", "r\"}"] {
            let chunk = json!({"choices": [{"delta": {"tool_calls": [
                {"index": 0, "function": {"name": "lookup_usage", "arguments": fragment}}
            ]}}]});
            let events = feed(&mut state, &chunk.to_string());
            assert_eq!(
                events,
                [StreamEvent::ToolCallArguments { index: 0, fragment: fragment.to_owned() }]
            );
        }
        feed(
            &mut state,
            &json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}).to_string(),
        );
        let response = state.finish().unwrap();
        let calls: Vec<_> = response.tool_calls().collect();
        assert_eq!(calls[0].arguments, json!({"path": "/var"}));
        assert_eq!(response.finish, FinishReason::ToolCalls);
    }

    #[test]
    fn a_stop_with_tool_calls_is_reported_as_tool_calls() {
        let mut state = StreamState::new(1024);
        feed(
            &mut state,
            &json!({"choices": [{"delta": {"tool_calls": [
            {"index": 0, "id": "c", "function": {"name": "n", "arguments": "{}"}}
        ]}, "finish_reason": "stop"}]})
            .to_string(),
        );
        assert_eq!(state.finish().unwrap().finish, FinishReason::ToolCalls);
    }

    #[test]
    fn a_stream_that_ends_without_saying_it_is_complete_is_invalid() {
        let mut state = StreamState::new(1024);
        feed(&mut state, &json!({"choices": [{"delta": {"content": "half"}}]}).to_string());
        assert_eq!(state.finish().unwrap_err().kind(), ErrorKind::InvalidResponse);
    }

    #[test]
    fn an_event_that_is_not_json_is_invalid_and_not_echoed() {
        let mut state = StreamState::new(1024);
        let error = try_feed(&mut state, "{\"key\": sk-leak-0123456789").unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidResponse);
        assert!(!error.to_string().contains("0123456789"));
    }

    #[test]
    fn an_error_in_the_middle_of_the_stream_is_unavailable_and_bounded() {
        let mut state = StreamState::new(1024);
        let long = "x".repeat(5000);
        let data = json!({"error": {"message": long, "type": "server_error"}}).to_string();
        let error = try_feed(&mut state, &data).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unavailable);
        assert!(error.message().len() < 400, "{}", error.message().len());
    }

    #[test]
    fn a_consumer_that_breaks_cancels_the_stream() {
        let mut state = StreamState::new(1024);
        let data = json!({"choices": [{"delta": {"content": "x"}}]}).to_string();
        let error = state.accept(&data, &mut |_| ControlFlow::Break(())).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Cancelled);
    }

    #[test]
    fn lines_make_events_and_the_last_event_needs_no_blank_line() {
        let mut pump = Pump::new(1024);
        let mut texts = Vec::new();
        let mut sink = |event: &StreamEvent| {
            if let StreamEvent::Text(text) = event {
                texts.push(text.clone());
            }
            ControlFlow::Continue(())
        };
        let first = format!("data: {}", json!({"choices": [{"delta": {"content": "Hi"}}]}));
        assert_eq!(pump.line(first.as_bytes(), &mut sink), ControlFlow::Continue(()));
        assert_eq!(pump.line(b"", &mut sink), ControlFlow::Continue(()));
        assert_eq!(pump.line(b": a comment", &mut sink), ControlFlow::Continue(()));
        let last =
            format!("data: {}", json!({"choices": [{"delta": {}, "finish_reason": "stop"}]}));
        assert_eq!(pump.line(last.as_bytes(), &mut sink), ControlFlow::Continue(()));
        let response = pump.end(&mut sink).unwrap();
        assert_eq!(response.text(), "Hi");
        assert_eq!(texts, ["Hi"]);
    }

    #[test]
    fn the_done_marker_stops_the_reading() {
        let mut pump = Pump::new(1024);
        let mut sink = |_: &StreamEvent| ControlFlow::Continue(());
        assert_eq!(pump.line(b"data: [DONE]", &mut sink), ControlFlow::Continue(()));
        assert_eq!(pump.line(b"", &mut sink), ControlFlow::Break(()));
        assert!(pump.end(&mut sink).is_ok());
    }

    #[test]
    fn the_size_of_the_answer_is_bounded() {
        let mut state = StreamState::new(8);
        let data = json!({"choices": [{"delta": {"content": "0123456789"}}]}).to_string();
        let error = try_feed(&mut state, &data).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ResponseTooLarge);
    }
}
