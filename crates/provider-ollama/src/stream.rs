use std::ops::ControlFlow;

use sysora_provider::{
    ErrorKind, ProviderError, Response, Sink, StreamAssembler, StreamEvent, Usage, snippet,
};

use crate::ids::IdSource;
use crate::wire::{WireReply, arguments, finish_reason, invalid, usage};

const ERROR_SNIPPET: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    More,
    Done,
}

#[derive(Debug)]
pub struct StreamState {
    assembler: StreamAssembler,
    ids: IdSource,
    calls: usize,
    finished: bool,
    model: Option<String>,
}

impl StreamState {
    pub fn new(limit: usize, ids: IdSource) -> Self {
        Self { assembler: StreamAssembler::new(limit), ids, calls: 0, finished: false, model: None }
    }

    pub fn accept(&mut self, line: &str, sink: Sink<'_>) -> Result<Flow, ProviderError> {
        if line.trim().is_empty() {
            return Ok(Flow::More);
        }
        let reply: WireReply = serde_json::from_str(line)
            .map_err(|_| invalid("a line of the stream does not have the documented shape"))?;
        if let Some(error) = &reply.error {
            return Err(stream_error(error));
        }
        if self.model.is_none() {
            self.model.clone_from(&reply.model);
        }
        let mut events = Vec::new();
        if let Some(message) = &reply.message {
            if let Some(text) = message.content.as_ref().filter(|text| !text.is_empty()) {
                events.push(StreamEvent::Text(text.clone()));
            }
            for call in message.tool_calls.iter().flatten() {
                let index = self.calls;
                self.calls += 1;
                let object = arguments(call.function.arguments.clone(), &call.function.name)?;
                events.push(StreamEvent::ToolCallStart {
                    index,
                    id: self.ids.next(),
                    name: call.function.name.clone(),
                });
                events.push(StreamEvent::ToolCallArguments { index, fragment: object.to_string() });
            }
        }
        if reply.done {
            self.finished = true;
            let counts = usage(&reply);
            if counts != Usage::default() {
                events.push(StreamEvent::Usage(counts));
            }
            events.push(StreamEvent::Finish(finish_reason(
                reply.done_reason.as_deref(),
                self.calls > 0,
            )));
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
        Ok(if reply.done { Flow::Done } else { Flow::More })
    }

    pub fn finish(self) -> Result<Response, ProviderError> {
        if !self.finished {
            return Err(invalid("the stream ended before the endpoint said that it was done"));
        }
        self.assembler.finish(self.model)
    }
}

fn stream_error(error: &serde_json::Value) -> ProviderError {
    let text = match error {
        serde_json::Value::String(text) => snippet(text.as_bytes(), ERROR_SNIPPET),
        other => snippet(other.to_string().as_bytes(), ERROR_SNIPPET),
    };
    ProviderError::new(
        ErrorKind::Unavailable,
        format!("the endpoint reported an error in the middle of the stream: {text}"),
    )
}

#[derive(Debug)]
pub struct Pump {
    state: StreamState,
    failure: Option<ProviderError>,
    finished: bool,
}

impl Pump {
    pub fn new(limit: usize, ids: IdSource) -> Self {
        Self { state: StreamState::new(limit, ids), failure: None, finished: false }
    }

    pub fn line(&mut self, line: &[u8], sink: Sink<'_>) -> ControlFlow<()> {
        let text = String::from_utf8_lossy(line);
        match self.state.accept(&text, sink) {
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

    pub fn end(self) -> Result<Response, ProviderError> {
        match self.failure {
            Some(error) => Err(error),
            None => self.state.finish(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ops::ControlFlow;

    use serde_json::json;
    use sysora_provider::{ErrorKind, FinishReason, ProviderError, StreamEvent, Usage};

    use super::{Flow, Pump, StreamState};
    use crate::ids::IdSource;

    fn try_feed(state: &mut StreamState, value: &serde_json::Value) -> Result<Flow, ProviderError> {
        state.accept(&value.to_string(), &mut |_| ControlFlow::Continue(()))
    }

    fn feed(state: &mut StreamState, value: &serde_json::Value) -> Vec<StreamEvent> {
        let mut seen = Vec::new();
        state
            .accept(&value.to_string(), &mut |event| {
                seen.push(event.clone());
                ControlFlow::Continue(())
            })
            .unwrap();
        seen
    }

    fn text(content: &str) -> serde_json::Value {
        json!({"model": "m", "message": {"role": "assistant", "content": content}, "done": false})
    }

    fn last() -> serde_json::Value {
        json!({"model": "m", "message": {"role": "assistant", "content": ""},
               "done_reason": "stop", "done": true, "prompt_eval_count": 11, "eval_count": 7})
    }

    #[test]
    fn text_lines_and_the_final_line_make_a_response() {
        let mut state = StreamState::new(1024, IdSource::default());
        assert_eq!(
            feed(&mut state, &text("The disk ")),
            [StreamEvent::Text("The disk ".to_owned())]
        );
        feed(&mut state, &text("is 91% full."));
        let events = feed(&mut state, &last());
        assert_eq!(
            events,
            [
                StreamEvent::Usage(Usage { input_tokens: Some(11), output_tokens: Some(7) }),
                StreamEvent::Finish(FinishReason::Stop)
            ]
        );
        let response = state.finish().unwrap();
        assert_eq!(response.text(), "The disk is 91% full.");
        assert_eq!(response.usage, Usage { input_tokens: Some(11), output_tokens: Some(7) });
        assert_eq!(response.model.as_deref(), Some("m"));
    }

    #[test]
    fn a_tool_call_arrives_whole_and_is_turned_into_start_and_arguments() {
        let mut state = StreamState::new(1024, IdSource::default());
        let line = json!({"message": {"role": "assistant", "content": "", "tool_calls": [
            {"function": {"name": "lookup_usage", "arguments": {"path": "/var"}}}
        ]}, "done": false});
        let events = feed(&mut state, &line);
        assert_eq!(
            events,
            [
                StreamEvent::ToolCallStart {
                    index: 0,
                    id: "call_1".to_owned(),
                    name: "lookup_usage".to_owned()
                },
                StreamEvent::ToolCallArguments {
                    index: 0,
                    fragment: "{\"path\":\"/var\"}".to_owned()
                }
            ]
        );
        feed(&mut state, &last());
        let response = state.finish().unwrap();
        assert_eq!(response.finish, FinishReason::ToolCalls);
        assert_eq!(response.tool_calls().next().unwrap().arguments, json!({"path": "/var"}));
    }

    #[test]
    fn a_stream_without_a_done_line_is_invalid() {
        let mut state = StreamState::new(1024, IdSource::default());
        feed(&mut state, &text("half"));
        assert_eq!(state.finish().unwrap_err().kind(), ErrorKind::InvalidResponse);
    }

    #[test]
    fn an_error_line_is_unavailable_and_bounded_and_garbage_is_invalid() {
        let mut state = StreamState::new(1024, IdSource::default());
        let error = try_feed(&mut state, &json!({"error": "x".repeat(5000)})).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unavailable);
        assert!(error.message().len() < 400);
        let error = state
            .accept("{\"key\": sk-leak-0123456789", &mut |_| ControlFlow::Continue(()))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidResponse);
        assert!(!error.to_string().contains("0123456789"));
    }

    #[test]
    fn a_consumer_that_breaks_cancels_the_stream() {
        let mut state = StreamState::new(1024, IdSource::default());
        let line = text("x").to_string();
        let error = state.accept(&line, &mut |_| ControlFlow::Break(())).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Cancelled);
    }

    #[test]
    fn the_size_of_the_answer_is_bounded() {
        let mut state = StreamState::new(8, IdSource::default());
        let error = try_feed(&mut state, &text("0123456789")).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ResponseTooLarge);
    }

    #[test]
    fn lines_make_events_and_a_done_line_stops_the_reading() {
        let mut pump = Pump::new(1024, IdSource::default());
        let mut texts = Vec::new();
        let mut sink = |event: &StreamEvent| {
            if let StreamEvent::Text(text) = event {
                texts.push(text.clone());
            }
            ControlFlow::Continue(())
        };
        assert_eq!(
            pump.line(text("Hel").to_string().as_bytes(), &mut sink),
            ControlFlow::Continue(())
        );
        assert_eq!(pump.line(b"", &mut sink), ControlFlow::Continue(()));
        assert_eq!(
            pump.line(text("lo").to_string().as_bytes(), &mut sink),
            ControlFlow::Continue(())
        );
        assert_eq!(pump.line(last().to_string().as_bytes(), &mut sink), ControlFlow::Break(()));
        let response = pump.end().unwrap();
        assert_eq!(response.text(), "Hello");
        assert_eq!(texts, ["Hel", "lo"]);
    }

    #[test]
    fn a_failed_line_is_remembered_and_returned_at_the_end() {
        let mut pump = Pump::new(1024, IdSource::default());
        let mut sink = |_: &StreamEvent| ControlFlow::Continue(());
        assert_eq!(pump.line(b"not json", &mut sink), ControlFlow::Break(()));
        assert_eq!(pump.end().unwrap_err().kind(), ErrorKind::InvalidResponse);
    }
}
