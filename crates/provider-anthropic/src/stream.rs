use std::collections::BTreeSet;
use std::ops::ControlFlow;

use serde::Deserialize;
use sysora_provider::{
    ErrorKind, ProviderError, Response, Sink, StreamAssembler, StreamEvent, Usage, snippet,
};
use sysora_provider_http::SseDecoder;

use crate::wire::{WireUsage, finish_reason, invalid};

const ERROR_SNIPPET: usize = 200;

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Event {
    MessageStart {
        message: StartMessage,
    },
    ContentBlockStart {
        index: usize,
        content_block: StartBlock,
    },
    ContentBlockDelta {
        index: usize,
        delta: BlockDelta,
    },
    MessageDelta {
        delta: MessageDelta,
        #[serde(default)]
        usage: Option<WireUsage>,
    },
    MessageStop {},
    Error {
        error: ErrorBody,
    },
    #[serde(other)]
    Ignored,
}

#[derive(Debug, Default, Deserialize)]
struct StartMessage {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    usage: Option<WireUsage>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum StartBlock {
    ToolUse {
        id: String,
        name: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum BlockDelta {
    TextDelta {
        text: String,
    },
    InputJsonDelta {
        partial_json: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Debug, Default, Deserialize)]
struct MessageDelta {
    #[serde(default)]
    stop_reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct ErrorBody {
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    More,
    Done,
}

#[derive(Debug)]
pub struct StreamState {
    assembler: StreamAssembler,
    tools: BTreeSet<usize>,
    finished: bool,
    model: Option<String>,
}

impl StreamState {
    pub fn new(limit: usize) -> Self {
        Self {
            assembler: StreamAssembler::new(limit),
            tools: BTreeSet::new(),
            finished: false,
            model: None,
        }
    }

    pub fn accept(&mut self, data: &str, sink: Sink<'_>) -> Result<Flow, ProviderError> {
        let event: Event = serde_json::from_str(data)
            .map_err(|_| invalid("an event of the stream does not have the documented shape"))?;
        let mut events = Vec::new();
        let mut flow = Flow::More;
        match event {
            Event::MessageStart { message } => {
                self.model = message.model;
                if let Some(input) = message.usage.and_then(|usage| usage.input_tokens) {
                    events.push(StreamEvent::Usage(Usage {
                        input_tokens: Some(input),
                        output_tokens: None,
                    }));
                }
            }
            Event::ContentBlockStart { index, content_block } => {
                if let StartBlock::ToolUse { id, name } = content_block {
                    self.tools.insert(index);
                    events.push(StreamEvent::ToolCallStart { index, id, name });
                }
            }
            Event::ContentBlockDelta { index, delta } => match delta {
                BlockDelta::TextDelta { text } if !text.is_empty() => {
                    events.push(StreamEvent::Text(text));
                }
                BlockDelta::InputJsonDelta { partial_json } if !partial_json.is_empty() => {
                    if !self.tools.contains(&index) {
                        return Err(invalid(
                            "a tool input arrived for a block that is not a tool use",
                        ));
                    }
                    events.push(StreamEvent::ToolCallArguments { index, fragment: partial_json });
                }
                _ => {}
            },
            Event::MessageDelta { delta, usage } => {
                if let Some(usage) =
                    usage.map(Usage::from).filter(|usage| *usage != Usage::default())
                {
                    events.push(StreamEvent::Usage(usage));
                }
                if let Some(reason) = delta.stop_reason {
                    self.finished = true;
                    events.push(StreamEvent::Finish(finish_reason(Some(&reason))));
                }
            }
            Event::MessageStop {} => {
                self.finished = true;
                flow = Flow::Done;
            }
            Event::Error { error } => return Err(stream_error(&error)),
            Event::Ignored => {}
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
        Ok(flow)
    }

    pub fn finish(self) -> Result<Response, ProviderError> {
        if !self.finished {
            return Err(invalid(
                "the stream ended before the endpoint said that the message was complete",
            ));
        }
        self.assembler.finish(self.model)
    }
}

fn stream_error(error: &ErrorBody) -> ProviderError {
    let kind = match error.kind.as_deref() {
        Some("rate_limit_error") => ErrorKind::RateLimited,
        Some("invalid_request_error") => ErrorKind::BadRequest,
        Some("authentication_error" | "permission_error") => ErrorKind::Unauthorized,
        Some("not_found_error") => ErrorKind::NotFound,
        _ => ErrorKind::Unavailable,
    };
    let message = error
        .message
        .as_deref()
        .map(|text| snippet(text.as_bytes(), ERROR_SNIPPET))
        .unwrap_or_default();
    ProviderError::new(
        kind,
        format!("the endpoint reported an error in the middle of the stream: {message}"),
    )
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

#[cfg(test)]
mod tests {
    use std::ops::ControlFlow;

    use serde_json::{Value, json};
    use sysora_provider::{ErrorKind, FinishReason, ProviderError, StreamEvent, Usage};

    use super::{Flow, Pump, StreamState};

    fn try_feed(state: &mut StreamState, value: &Value) -> Result<Flow, ProviderError> {
        state.accept(&value.to_string(), &mut |_| ControlFlow::Continue(()))
    }

    fn feed(state: &mut StreamState, value: &Value) -> Vec<StreamEvent> {
        let mut seen = Vec::new();
        state
            .accept(&value.to_string(), &mut |event| {
                seen.push(event.clone());
                ControlFlow::Continue(())
            })
            .unwrap();
        seen
    }

    fn nothing() -> Vec<StreamEvent> {
        Vec::new()
    }

    fn start() -> Value {
        json!({"type": "message_start", "message": {"id": "msg_01", "type": "message", "role": "assistant",
            "model": "m", "content": [], "stop_reason": null, "usage": {"input_tokens": 11, "output_tokens": 1}}})
    }

    fn text_delta(text: &str) -> Value {
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": text}})
    }

    fn finish(reason: &str, output: u32) -> Value {
        json!({"type": "message_delta", "delta": {"stop_reason": reason, "stop_sequence": null},
               "usage": {"output_tokens": output}})
    }

    #[test]
    fn a_text_message_is_assembled_with_the_counts_of_both_ends() {
        let mut state = StreamState::new(1024);
        let events = feed(&mut state, &start());
        assert_eq!(
            events,
            [StreamEvent::Usage(Usage { input_tokens: Some(11), output_tokens: None })]
        );
        assert_eq!(feed(&mut state, &json!({"type": "ping"})), nothing());
        feed(
            &mut state,
            &json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
        );
        assert_eq!(
            feed(&mut state, &text_delta("The disk ")),
            [StreamEvent::Text("The disk ".to_owned())]
        );
        feed(&mut state, &text_delta("is 91% full."));
        feed(&mut state, &json!({"type": "content_block_stop", "index": 0}));
        let events = feed(&mut state, &finish("end_turn", 7));
        assert_eq!(
            events,
            [
                StreamEvent::Usage(Usage { input_tokens: None, output_tokens: Some(7) }),
                StreamEvent::Finish(FinishReason::Stop)
            ]
        );
        assert_eq!(try_feed(&mut state, &json!({"type": "message_stop"})).unwrap(), Flow::Done);
        let response = state.finish().unwrap();
        assert_eq!(response.text(), "The disk is 91% full.");
        assert_eq!(response.usage, Usage { input_tokens: Some(11), output_tokens: Some(7) });
        assert_eq!(response.model.as_deref(), Some("m"));
    }

    #[test]
    fn a_tool_use_block_streams_its_input_as_json_fragments() {
        let mut state = StreamState::new(1024);
        feed(&mut state, &start());
        let events = feed(
            &mut state,
            &json!({"type": "content_block_start", "index": 1,
            "content_block": {"type": "tool_use", "id": "toolu_01", "name": "lookup_usage", "input": {}}}),
        );
        assert_eq!(
            events,
            [StreamEvent::ToolCallStart {
                index: 1,
                id: "toolu_01".to_owned(),
                name: "lookup_usage".to_owned()
            }]
        );
        for fragment in ["", "{\"pa", "th\":\"/va", "r\"}"] {
            let delta = json!({"type": "content_block_delta", "index": 1,
                "delta": {"type": "input_json_delta", "partial_json": fragment}});
            feed(&mut state, &delta);
        }
        feed(&mut state, &finish("tool_use", 14));
        feed(&mut state, &json!({"type": "message_stop"}));
        let response = state.finish().unwrap();
        let calls: Vec<_> = response.tool_calls().collect();
        assert_eq!(calls[0].arguments, json!({"path": "/var"}));
        assert_eq!(response.finish, FinishReason::ToolCalls);
    }

    #[test]
    fn a_tool_input_for_a_block_that_is_not_a_tool_is_invalid() {
        let mut state = StreamState::new(1024);
        let delta = json!({"type": "content_block_delta", "index": 3,
            "delta": {"type": "input_json_delta", "partial_json": "{}"}});
        assert_eq!(try_feed(&mut state, &delta).unwrap_err().kind(), ErrorKind::InvalidResponse);
    }

    #[test]
    fn thinking_deltas_and_unknown_events_are_ignored() {
        let mut state = StreamState::new(1024);
        let thinking = json!({"type": "content_block_delta", "index": 0,
            "delta": {"type": "thinking_delta", "thinking": "hmm"}});
        assert_eq!(feed(&mut state, &thinking), nothing());
        assert_eq!(feed(&mut state, &json!({"type": "something_new", "x": 1})), nothing());
    }

    #[test]
    fn error_events_map_to_the_taxonomy_and_are_bounded() {
        for (name, kind) in [
            ("overloaded_error", ErrorKind::Unavailable),
            ("api_error", ErrorKind::Unavailable),
            ("rate_limit_error", ErrorKind::RateLimited),
            ("invalid_request_error", ErrorKind::BadRequest),
            ("authentication_error", ErrorKind::Unauthorized),
            ("not_found_error", ErrorKind::NotFound),
        ] {
            let mut state = StreamState::new(1024);
            let event =
                json!({"type": "error", "error": {"type": name, "message": "x".repeat(5000)}});
            let error = try_feed(&mut state, &event).unwrap_err();
            assert_eq!(error.kind(), kind, "{name}");
            assert!(error.message().len() < 400);
        }
    }

    #[test]
    fn garbage_is_invalid_and_not_echoed_and_a_stream_without_an_end_is_invalid() {
        let mut state = StreamState::new(1024);
        let error = state
            .accept("{\"key\": sk-leak-0123456789", &mut |_| ControlFlow::Continue(()))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidResponse);
        assert!(!error.to_string().contains("0123456789"));
        feed(&mut state, &start());
        feed(&mut state, &text_delta("half"));
        assert_eq!(state.finish().unwrap_err().kind(), ErrorKind::InvalidResponse);
    }

    #[test]
    fn a_message_stop_alone_completes_the_stream() {
        let mut state = StreamState::new(1024);
        feed(&mut state, &start());
        feed(&mut state, &text_delta("Hi"));
        assert_eq!(try_feed(&mut state, &json!({"type": "message_stop"})).unwrap(), Flow::Done);
        let response = state.finish().unwrap();
        assert_eq!(response.text(), "Hi");
        assert_eq!(response.finish, FinishReason::Stop);
    }

    #[test]
    fn a_consumer_that_breaks_cancels_the_stream() {
        let mut state = StreamState::new(1024);
        let error = state
            .accept(&text_delta("x").to_string(), &mut |_| ControlFlow::Break(()))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Cancelled);
    }

    #[test]
    fn the_size_of_the_answer_is_bounded() {
        let mut state = StreamState::new(8);
        let error = try_feed(&mut state, &text_delta("0123456789")).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ResponseTooLarge);
    }

    #[test]
    fn lines_make_events_and_the_stop_event_ends_the_reading() {
        let mut pump = Pump::new(1024);
        let mut sink = |_: &StreamEvent| ControlFlow::Continue(());
        let lines = [
            "event: message_start".to_owned(),
            format!("data: {}", start()),
            String::new(),
            "event: content_block_delta".to_owned(),
            format!("data: {}", text_delta("Hi")),
            String::new(),
            format!("data: {}", finish("end_turn", 2)),
            String::new(),
        ];
        for line in &lines {
            assert_eq!(pump.line(line.as_bytes(), &mut sink), ControlFlow::Continue(()));
        }
        assert_eq!(pump.line(b"event: message_stop", &mut sink), ControlFlow::Continue(()));
        assert_eq!(
            pump.line(b"data: {\"type\": \"message_stop\"}", &mut sink),
            ControlFlow::Continue(())
        );
        assert_eq!(pump.line(b"", &mut sink), ControlFlow::Break(()));
        assert_eq!(pump.end(&mut sink).unwrap().text(), "Hi");
    }
}
