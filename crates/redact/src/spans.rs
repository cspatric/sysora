use std::borrow::Cow;

use crate::Kind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Span {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) kind: Kind,
}

#[derive(Debug, Default)]
pub(crate) struct Spans {
    items: Vec<Span>,
}

pub(crate) fn floor_boundary(text: &str, mut index: usize) -> usize {
    if index >= text.len() {
        return text.len();
    }
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

pub(crate) fn ceil_boundary(text: &str, mut index: usize) -> usize {
    if index >= text.len() {
        return text.len();
    }
    while index < text.len() && !text.is_char_boundary(index) {
        index += 1;
    }
    index
}

impl Spans {
    pub(crate) fn push(&mut self, text: &str, start: usize, end: usize, kind: Kind) {
        let start = floor_boundary(text, start);
        let end = ceil_boundary(text, end);
        if end > start {
            self.items.push(Span { start, end, kind });
        }
    }

    pub(crate) fn merged(mut self) -> Vec<Span> {
        self.items.sort_unstable_by_key(|span| (span.start, std::cmp::Reverse(span.end)));
        let mut merged: Vec<Span> = Vec::with_capacity(self.items.len());
        for span in self.items {
            match merged.last_mut() {
                Some(last) if span.start < last.end => {
                    last.end = last.end.max(span.end);
                    last.kind = last.kind.min(span.kind);
                }
                _ => merged.push(span),
            }
        }
        merged
    }
}

pub(crate) fn assemble(text: &str, spans: Vec<Span>) -> Cow<'_, str> {
    if spans.is_empty() {
        return Cow::Borrowed(text);
    }
    let mut output = String::with_capacity(text.len());
    let mut cursor = 0;
    for span in spans {
        if let Some(kept) = text.get(cursor..span.start) {
            output.push_str(kept);
        }
        output.push_str(span.kind.mask());
        cursor = span.end;
    }
    if let Some(rest) = text.get(cursor..) {
        output.push_str(rest);
    }
    Cow::Owned(output)
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use super::{Span, Spans, assemble, ceil_boundary, floor_boundary};
    use crate::Kind;

    #[test]
    fn boundaries_move_to_the_nearest_character_edge() {
        let text = "aé b";
        assert_eq!(floor_boundary(text, 2), 1);
        assert_eq!(ceil_boundary(text, 2), 3);
        assert_eq!(floor_boundary(text, 99), text.len());
        assert_eq!(ceil_boundary(text, 99), text.len());
        assert_eq!(floor_boundary(text, 0), 0);
    }

    #[test]
    fn overlapping_spans_merge_and_keep_the_stronger_kind() {
        let text = "0123456789abcdef";
        let mut spans = Spans::default();
        spans.push(text, 2, 8, Kind::HighEntropy);
        spans.push(text, 4, 10, Kind::ServiceToken);
        spans.push(text, 12, 14, Kind::Email);
        let merged = spans.merged();
        assert_eq!(
            merged,
            vec![
                Span { start: 2, end: 10, kind: Kind::ServiceToken },
                Span { start: 12, end: 14, kind: Kind::Email },
            ]
        );
    }

    #[test]
    fn touching_spans_stay_separate() {
        let text = "0123456789";
        let mut spans = Spans::default();
        spans.push(text, 0, 4, Kind::Jwt);
        spans.push(text, 4, 8, Kind::Jwt);
        assert_eq!(spans.merged().len(), 2);
    }

    #[test]
    fn empty_spans_are_ignored() {
        let mut spans = Spans::default();
        spans.push("abc", 2, 2, Kind::Jwt);
        spans.push("abc", 3, 1, Kind::Jwt);
        assert_eq!(spans.merged().len(), 0);
    }

    #[test]
    fn spans_cut_inside_a_character_grow_to_whole_characters() {
        let text = "xéy";
        let mut spans = Spans::default();
        spans.push(text, 2, 2, Kind::Jwt);
        spans.push(text, 2, 3, Kind::Jwt);
        let merged = spans.merged();
        assert_eq!(merged, vec![Span { start: 1, end: 3, kind: Kind::Jwt }]);
        assert_eq!(assemble(text, merged), "x[REDACTED:jwt]y");
    }

    #[test]
    fn assembling_without_spans_borrows() {
        assert!(matches!(assemble("plain", Vec::new()), Cow::Borrowed("plain")));
    }

    #[test]
    fn assembling_replaces_each_span_with_its_mask() {
        let text = "a SECRET b TOKEN c";
        let spans = vec![
            Span { start: 2, end: 8, kind: Kind::SecretField },
            Span { start: 11, end: 16, kind: Kind::Bearer },
        ];
        assert_eq!(assemble(text, spans), "a [REDACTED:secret_field] b [REDACTED:bearer] c");
    }
}
