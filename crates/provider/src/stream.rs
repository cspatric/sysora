use std::collections::BTreeMap;

use serde_json::Value;

use crate::class::Sensitivity;
use crate::error::{ErrorKind, ProviderError};
use crate::message::{FinishReason, Message, Part, Response, Role, ToolCall, Usage};
use crate::provider::StreamEvent;

#[derive(Debug, Default)]
struct PartialCall {
    id: String,
    name: String,
    arguments: String,
}

#[derive(Debug)]
pub struct StreamAssembler {
    text: String,
    calls: BTreeMap<usize, PartialCall>,
    usage: Usage,
    finish: Option<FinishReason>,
    bytes: usize,
    limit: usize,
}

impl StreamAssembler {
    pub fn new(limit: usize) -> Self {
        Self {
            text: String::new(),
            calls: BTreeMap::new(),
            usage: Usage::default(),
            finish: None,
            bytes: 0,
            limit,
        }
    }

    pub fn push(&mut self, event: &StreamEvent) -> Result<(), ProviderError> {
        match event {
            StreamEvent::Text(delta) => {
                self.account(delta.len())?;
                self.text.push_str(delta);
            }
            StreamEvent::ToolCallStart { index, id, name } => {
                self.account(id.len() + name.len())?;
                let call = self.calls.entry(*index).or_default();
                call.id.clone_from(id);
                call.name.clone_from(name);
            }
            StreamEvent::ToolCallArguments { index, fragment } => {
                self.account(fragment.len())?;
                self.calls.entry(*index).or_default().arguments.push_str(fragment);
            }
            StreamEvent::Usage(usage) => {
                self.usage.input_tokens = usage.input_tokens.or(self.usage.input_tokens);
                self.usage.output_tokens = usage.output_tokens.or(self.usage.output_tokens);
            }
            StreamEvent::Finish(reason) => self.finish = Some(*reason),
        }
        Ok(())
    }

    fn account(&mut self, added: usize) -> Result<(), ProviderError> {
        self.bytes = self.bytes.saturating_add(added);
        if self.bytes > self.limit {
            return Err(ProviderError::new(
                ErrorKind::ResponseTooLarge,
                format!("the streamed answer is larger than the limit of {} bytes", self.limit),
            ));
        }
        Ok(())
    }

    pub fn finish(self, model: Option<String>) -> Result<Response, ProviderError> {
        let mut parts = Vec::new();
        if !self.text.is_empty() {
            parts.push(Part::Text { text: self.text, label: Sensitivity::Aggregate });
        }
        let has_calls = !self.calls.is_empty();
        for (_, call) in self.calls {
            let arguments = if call.arguments.trim().is_empty() {
                Value::Object(serde_json::Map::new())
            } else {
                serde_json::from_str(&call.arguments).map_err(|_| {
                    ProviderError::new(
                        ErrorKind::InvalidResponse,
                        format!("the arguments of tool call `{}` are not valid JSON", call.name),
                    )
                })?
            };
            parts.push(Part::ToolCall(ToolCall {
                id: call.id,
                name: call.name,
                arguments,
                label: Sensitivity::Aggregate,
            }));
        }
        let finish = match (self.finish, has_calls) {
            (Some(reason), _) => reason,
            (None, true) => FinishReason::ToolCalls,
            (None, false) => FinishReason::Stop,
        };
        Ok(Response {
            message: Message::new(Role::Assistant, parts),
            finish,
            usage: self.usage,
            model,
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::StreamAssembler;
    use crate::error::ErrorKind;
    use crate::message::{FinishReason, Usage};
    use crate::provider::StreamEvent;

    fn feed(assembler: &mut StreamAssembler, events: &[StreamEvent]) {
        for event in events {
            assembler.push(event).unwrap();
        }
    }

    #[test]
    fn text_deltas_join_in_order() {
        let mut assembler = StreamAssembler::new(1024);
        feed(
            &mut assembler,
            &[
                StreamEvent::Text("Hel".to_owned()),
                StreamEvent::Text("lo".to_owned()),
                StreamEvent::Usage(Usage { input_tokens: Some(4), output_tokens: None }),
                StreamEvent::Usage(Usage { input_tokens: None, output_tokens: Some(2) }),
                StreamEvent::Finish(FinishReason::Stop),
            ],
        );
        let response = assembler.finish(Some("m".to_owned())).unwrap();
        assert_eq!(response.text(), "Hello");
        assert_eq!(response.usage, Usage { input_tokens: Some(4), output_tokens: Some(2) });
        assert_eq!(response.finish, FinishReason::Stop);
        assert_eq!(response.model.as_deref(), Some("m"));
    }

    #[test]
    fn tool_call_fragments_are_joined_and_parsed_once_complete() {
        let mut assembler = StreamAssembler::new(1024);
        feed(
            &mut assembler,
            &[
                StreamEvent::ToolCallStart {
                    index: 0,
                    id: "c1".to_owned(),
                    name: "lookup".to_owned(),
                },
                StreamEvent::ToolCallArguments { index: 0, fragment: "{\"host\":".to_owned() },
                StreamEvent::ToolCallStart {
                    index: 1,
                    id: "c2".to_owned(),
                    name: "other".to_owned(),
                },
                StreamEvent::ToolCallArguments { index: 0, fragment: "\"alpha\"}".to_owned() },
            ],
        );
        let response = assembler.finish(None).unwrap();
        let calls: Vec<_> = response.tool_calls().collect();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].arguments, json!({"host": "alpha"}));
        assert_eq!(calls[1].arguments, json!({}));
        assert_eq!(response.finish, FinishReason::ToolCalls);
    }

    #[test]
    fn broken_tool_arguments_are_an_invalid_response() {
        let mut assembler = StreamAssembler::new(1024);
        feed(
            &mut assembler,
            &[
                StreamEvent::ToolCallStart {
                    index: 0,
                    id: "c1".to_owned(),
                    name: "lookup".to_owned(),
                },
                StreamEvent::ToolCallArguments { index: 0, fragment: "{\"host\":".to_owned() },
            ],
        );
        assert_eq!(assembler.finish(None).unwrap_err().kind(), ErrorKind::InvalidResponse);
    }

    #[test]
    fn the_total_size_is_bounded() {
        let mut assembler = StreamAssembler::new(8);
        assembler.push(&StreamEvent::Text("12345".to_owned())).unwrap();
        let error = assembler.push(&StreamEvent::Text("6789".to_owned())).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ResponseTooLarge);
    }

    #[test]
    fn any_split_of_the_same_answer_gives_the_same_response() {
        let full_text = "The disk fills at about two gigabytes per hour.";
        let full_args = "{\"path\":\"/var/lib\",\"depth\":2}";
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move |bound: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            usize::try_from(state % u64::try_from(bound).unwrap()).unwrap()
        };
        for _ in 0..200 {
            let mut events = Vec::new();
            let mut rest = full_text;
            while !rest.is_empty() {
                let mut cut = 1 + next(rest.len());
                while !rest.is_char_boundary(cut) {
                    cut += 1;
                }
                events.push(StreamEvent::Text(rest[..cut].to_owned()));
                rest = &rest[cut..];
            }
            events.push(StreamEvent::ToolCallStart {
                index: 0,
                id: "c".to_owned(),
                name: "scan".to_owned(),
            });
            let mut rest = full_args;
            while !rest.is_empty() {
                let cut = 1 + next(rest.len());
                events.push(StreamEvent::ToolCallArguments {
                    index: 0,
                    fragment: rest[..cut].to_owned(),
                });
                rest = &rest[cut..];
            }
            let mut assembler = StreamAssembler::new(4096);
            feed(&mut assembler, &events);
            let response = assembler.finish(None).unwrap();
            assert_eq!(response.text(), full_text);
            assert_eq!(
                response.tool_calls().next().unwrap().arguments,
                json!({"path": "/var/lib", "depth": 2})
            );
        }
    }
}
