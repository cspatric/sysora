#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}

#[derive(Debug, Default)]
pub struct SseDecoder {
    event: Option<String>,
    data: Vec<String>,
}

impl SseDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_line(&mut self, line: &[u8]) -> Option<SseEvent> {
        if line.is_empty() {
            return self.dispatch();
        }
        let text = String::from_utf8_lossy(line);
        if text.starts_with(':') {
            return None;
        }
        let (field, value) = match text.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (text.as_ref(), ""),
        };
        match field {
            "event" => self.event = Some(value.to_owned()),
            "data" => self.data.push(value.to_owned()),
            _ => {}
        }
        None
    }

    pub fn finish(&mut self) -> Option<SseEvent> {
        self.dispatch()
    }

    fn dispatch(&mut self) -> Option<SseEvent> {
        let event = self.event.take();
        if self.data.is_empty() {
            return None;
        }
        let data = std::mem::take(&mut self.data).join("\n");
        Some(SseEvent { event, data })
    }
}

#[cfg(test)]
mod tests {
    use super::{SseDecoder, SseEvent};

    fn decode(text: &str) -> Vec<SseEvent> {
        let mut decoder = SseDecoder::new();
        let mut events: Vec<SseEvent> =
            text.split('\n').filter_map(|line| decoder.push_line(line.as_bytes())).collect();
        events.extend(decoder.finish());
        events
    }

    #[test]
    fn an_event_is_dispatched_at_the_blank_line() {
        let events = decode("event: delta\ndata: {\"a\":1}\n\ndata: [DONE]\n\n");
        assert_eq!(
            events,
            [
                SseEvent { event: Some("delta".to_owned()), data: "{\"a\":1}".to_owned() },
                SseEvent { event: None, data: "[DONE]".to_owned() },
            ]
        );
    }

    #[test]
    fn comments_unknown_fields_and_empty_events_are_ignored() {
        let events = decode(": keep-alive\nid: 7\nretry: 100\n\nevent: ping\n\ndata: x\n\n");
        assert_eq!(events, [SseEvent { event: None, data: "x".to_owned() }]);
    }

    #[test]
    fn several_data_lines_join_with_a_newline_and_one_leading_space_is_stripped() {
        let events = decode("data: one\ndata:  two\ndata:three\n\n");
        assert_eq!(events[0].data, "one\n two\nthree");
    }

    #[test]
    fn a_last_event_without_a_blank_line_is_not_lost() {
        let events = decode("data: tail");
        assert_eq!(events, [SseEvent { event: None, data: "tail".to_owned() }]);
    }
}
