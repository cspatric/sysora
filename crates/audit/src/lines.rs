use std::io::{self, BufRead, Read};

pub(crate) const MAX_LINE_BYTES: usize = 96 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Line {
    Complete(Vec<u8>),
    Torn(usize),
    Oversized,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct LineRead {
    pub start: u64,
    pub line: Line,
}

pub(crate) struct LineReader<R> {
    reader: R,
    offset: u64,
}

impl<R: BufRead> LineReader<R> {
    pub fn new(reader: R) -> Self {
        Self { reader, offset: 0 }
    }

    pub fn next_line(&mut self) -> io::Result<Option<LineRead>> {
        let start = self.offset;
        let mut buffer = Vec::new();
        let limit = u64::try_from(MAX_LINE_BYTES).unwrap_or(u64::MAX).saturating_add(1);
        let read = self.reader.by_ref().take(limit).read_until(b'\n', &mut buffer)?;
        if read == 0 {
            return Ok(None);
        }
        let consumed = u64::try_from(read).unwrap_or(u64::MAX);
        if buffer.last() == Some(&b'\n') {
            buffer.pop();
            self.offset += consumed;
            return Ok(Some(LineRead { start, line: Line::Complete(buffer) }));
        }
        if read <= MAX_LINE_BYTES {
            self.offset += consumed;
            return Ok(Some(LineRead { start, line: Line::Torn(read) }));
        }
        let skipped = self.discard_rest()?;
        self.offset += consumed + skipped;
        Ok(Some(LineRead { start, line: Line::Oversized }))
    }

    fn discard_rest(&mut self) -> io::Result<u64> {
        let mut skipped = 0_u64;
        loop {
            let available = self.reader.fill_buf()?;
            if available.is_empty() {
                return Ok(skipped);
            }
            let length = available.len();
            if let Some(index) = available.iter().position(|byte| *byte == b'\n') {
                self.reader.consume(index + 1);
                return Ok(skipped + u64::try_from(index + 1).unwrap_or(u64::MAX));
            }
            self.reader.consume(length);
            skipped += u64::try_from(length).unwrap_or(u64::MAX);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::{Line, LineRead, LineReader, MAX_LINE_BYTES};

    fn lines(input: &[u8]) -> Vec<LineRead> {
        let mut reader = LineReader::new(Cursor::new(input.to_vec()));
        let mut found = Vec::new();
        while let Some(line) = reader.next_line().unwrap() {
            found.push(line);
        }
        found
    }

    #[test]
    fn complete_lines_lose_their_newline_and_report_their_offsets() {
        let found = lines(b"one\ntwo\n\nthree\n");
        let starts: Vec<u64> = found.iter().map(|line| line.start).collect();
        assert_eq!(starts, [0, 4, 8, 9]);
        assert_eq!(found[0].line, Line::Complete(b"one".to_vec()));
        assert_eq!(found[2].line, Line::Complete(Vec::new()));
    }

    #[test]
    fn an_unterminated_last_line_is_torn() {
        let found = lines(b"one\ntw");
        assert_eq!(found[1], LineRead { start: 4, line: Line::Torn(2) });
    }

    #[test]
    fn an_oversized_line_is_skipped_up_to_its_newline() {
        let mut input = vec![b'a'; MAX_LINE_BYTES + 50];
        input.push(b'\n');
        input.extend_from_slice(b"next\n");
        let found = lines(&input);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].line, Line::Oversized);
        assert_eq!(found[1].line, Line::Complete(b"next".to_vec()));
        assert_eq!(found[1].start, u64::try_from(MAX_LINE_BYTES + 51).unwrap());
    }

    #[test]
    fn a_line_of_exactly_the_limit_is_accepted() {
        let mut input = vec![b'a'; MAX_LINE_BYTES];
        input.push(b'\n');
        let found = lines(&input);
        assert!(matches!(&found[0].line, Line::Complete(bytes) if bytes.len() == MAX_LINE_BYTES));
    }

    #[test]
    fn an_oversized_unterminated_line_ends_the_input() {
        let found = lines(&vec![b'a'; MAX_LINE_BYTES * 2]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].line, Line::Oversized);
    }
}
