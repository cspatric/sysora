use sysora_provider::{ErrorKind, ProviderError};

#[derive(Debug)]
pub struct LineReader {
    pending: Vec<u8>,
    limit: usize,
}

impl LineReader {
    pub fn new(limit: usize) -> Self {
        Self { pending: Vec::new(), limit }
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<Vec<u8>>, ProviderError> {
        let mut lines = Vec::new();
        for &byte in bytes {
            if byte == b'\n' {
                let mut line = std::mem::take(&mut self.pending);
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                lines.push(line);
            } else {
                if self.pending.len() >= self.limit {
                    return Err(ProviderError::new(
                        ErrorKind::ResponseTooLarge,
                        format!(
                            "a line of the stream is longer than the limit of {} bytes",
                            self.limit
                        ),
                    ));
                }
                self.pending.push(byte);
            }
        }
        Ok(lines)
    }

    pub fn finish(self) -> Option<Vec<u8>> {
        if self.pending.is_empty() { None } else { Some(self.pending) }
    }
}

#[cfg(test)]
mod tests {
    use sysora_provider::ErrorKind;

    use super::LineReader;

    #[test]
    fn lines_are_split_at_newlines_and_carriage_returns_are_dropped() {
        let mut reader = LineReader::new(100);
        let lines = reader.push(b"one\r\ntwo\n\nthree").unwrap();
        assert_eq!(lines, [b"one".to_vec(), b"two".to_vec(), Vec::new()]);
        assert_eq!(reader.finish(), Some(b"three".to_vec()));
    }

    #[test]
    fn a_line_longer_than_the_limit_is_refused() {
        let mut reader = LineReader::new(8);
        assert!(reader.push(b"12345678").is_ok());
        let error = reader.push(b"9").unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ResponseTooLarge);
    }

    #[test]
    fn any_chunking_of_the_same_bytes_gives_the_same_lines() {
        let text = b"data: {\"a\":1}\n\ndata: {\"b\":2}\r\n\nlast without newline";
        let expected: Vec<&[u8]> = text.split(|byte| *byte == b'\n').collect();
        let mut state = 0x9e37_79b9_u64;
        for _ in 0..300 {
            let mut reader = LineReader::new(1000);
            let mut lines: Vec<Vec<u8>> = Vec::new();
            let mut rest = &text[..];
            while !rest.is_empty() {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                let cut = 1 + usize::try_from(state % u64::try_from(rest.len()).unwrap()).unwrap();
                lines.extend(reader.push(&rest[..cut]).unwrap());
                rest = &rest[cut..];
            }
            lines.extend(reader.finish());
            let cleaned: Vec<Vec<u8>> = expected
                .iter()
                .map(|line| line.strip_suffix(b"\r").unwrap_or(line).to_vec())
                .collect();
            assert_eq!(lines, cleaned);
        }
    }
}
