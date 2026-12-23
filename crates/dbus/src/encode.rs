use crate::decode::MAX_ARRAY_BYTES;
use crate::error::DbusError;

#[derive(Clone, Copy, Debug)]
pub struct ArrayStart {
    length_at: usize,
    content_at: usize,
}

#[derive(Debug, Default)]
pub struct Encoder {
    buffer: Vec<u8>,
}

fn length(value: usize) -> Result<u32, DbusError> {
    u32::try_from(value).map_err(|_| DbusError::LimitExceeded("encoded length"))
}

impl Encoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.buffer.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buffer.is_empty()
    }

    pub fn bytes(&self) -> &[u8] {
        &self.buffer
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.buffer
    }

    pub fn raw(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
    }

    pub fn align(&mut self, boundary: usize) {
        let padding = (boundary - self.buffer.len() % boundary) % boundary;
        self.buffer.resize(self.buffer.len() + padding, 0);
    }

    pub fn u8(&mut self, value: u8) {
        self.buffer.push(value);
    }

    pub fn u16(&mut self, value: u16) {
        self.align(2);
        self.buffer.extend_from_slice(&value.to_le_bytes());
    }

    pub fn u32(&mut self, value: u32) {
        self.align(4);
        self.buffer.extend_from_slice(&value.to_le_bytes());
    }

    pub fn u64(&mut self, value: u64) {
        self.align(8);
        self.buffer.extend_from_slice(&value.to_le_bytes());
    }

    pub fn i32(&mut self, value: i32) {
        self.u32(u32::from_ne_bytes(value.to_ne_bytes()));
    }

    pub fn boolean(&mut self, value: bool) {
        self.u32(u32::from(value));
    }

    pub fn string(&mut self, text: &str) -> Result<(), DbusError> {
        let size = length(text.len())?;
        self.u32(size);
        self.buffer.extend_from_slice(text.as_bytes());
        self.buffer.push(0);
        Ok(())
    }

    pub fn signature(&mut self, text: &str) -> Result<(), DbusError> {
        let size =
            u8::try_from(text.len()).map_err(|_| DbusError::LimitExceeded("signature length"))?;
        self.buffer.push(size);
        self.buffer.extend_from_slice(text.as_bytes());
        self.buffer.push(0);
        Ok(())
    }

    pub fn begin_array(&mut self, element_alignment: usize) -> ArrayStart {
        self.align(4);
        let length_at = self.buffer.len();
        self.buffer.extend_from_slice(&[0; 4]);
        self.align(element_alignment);
        ArrayStart { length_at, content_at: self.buffer.len() }
    }

    pub fn end_array(&mut self, start: ArrayStart) -> Result<(), DbusError> {
        let size = length(self.buffer.len() - start.content_at)?;
        if size > MAX_ARRAY_BYTES {
            return Err(DbusError::LimitExceeded("array length"));
        }
        self.buffer[start.length_at..start.length_at + 4].copy_from_slice(&size.to_le_bytes());
        Ok(())
    }

    pub fn variant(
        &mut self,
        signature: &str,
        write: impl FnOnce(&mut Self) -> Result<(), DbusError>,
    ) -> Result<(), DbusError> {
        self.signature(signature)?;
        write(self)
    }
}

#[cfg(test)]
mod tests {
    use super::Encoder;
    use crate::decode::{Decoder, Endian};
    use crate::error::DbusError;

    #[test]
    fn values_are_padded_to_their_alignment() {
        let mut encoder = Encoder::new();
        encoder.u8(1);
        encoder.u32(2);
        encoder.u8(3);
        encoder.u64(4);
        assert_eq!(
            encoder.bytes(),
            [1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(encoder.len(), 24);
        assert!(!encoder.is_empty());
    }

    #[test]
    fn a_string_has_a_length_the_bytes_and_a_terminator() {
        let mut encoder = Encoder::new();
        encoder.string("hi").unwrap();
        assert_eq!(encoder.bytes(), [2, 0, 0, 0, b'h', b'i', 0]);
        let mut signature = Encoder::new();
        signature.signature("as").unwrap();
        assert_eq!(signature.bytes(), [2, b'a', b's', 0]);
        assert!(Encoder::new().signature(&"y".repeat(256)).is_err());
    }

    #[test]
    fn an_empty_array_still_pads_to_its_element_alignment() {
        let mut encoder = Encoder::new();
        let start = encoder.begin_array(8);
        encoder.end_array(start).unwrap();
        assert_eq!(encoder.bytes(), [0, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn the_length_of_an_array_excludes_the_leading_padding() {
        let mut encoder = Encoder::new();
        encoder.u8(1);
        let start = encoder.begin_array(8);
        encoder.u64(5);
        encoder.end_array(start).unwrap();
        assert_eq!(&encoder.bytes()[4..8], [8, 0, 0, 0]);
        assert_eq!(encoder.len(), 16);
    }

    #[test]
    fn what_is_encoded_decodes_to_the_same_values() {
        let mut encoder = Encoder::new();
        encoder.u8(7);
        encoder.boolean(true);
        encoder.i32(-9);
        encoder.u16(513);
        encoder.u64(1 << 40);
        encoder.string("unit.service").unwrap();
        let start = encoder.begin_array(4);
        for item in [1_u32, 2, 3] {
            encoder.u32(item);
        }
        encoder.end_array(start).unwrap();
        encoder
            .variant("t", |inner| {
                inner.u64(99);
                Ok(())
            })
            .unwrap();
        let bytes = encoder.into_bytes();
        let mut decoder = Decoder::new(&bytes, Endian::Little);
        assert_eq!(decoder.u8().unwrap(), 7);
        assert!(decoder.boolean().unwrap());
        assert_eq!(decoder.i32().unwrap(), -9);
        assert_eq!(decoder.u16().unwrap(), 513);
        assert_eq!(decoder.u64().unwrap(), 1 << 40);
        assert_eq!(decoder.string().unwrap(), "unit.service");
        let cursor = decoder.array(4).unwrap();
        let mut items = Vec::new();
        while decoder.has_more(cursor) {
            items.push(decoder.u32().unwrap());
        }
        decoder.finish_array(cursor).unwrap();
        assert_eq!(items, [1, 2, 3]);
        assert_eq!(decoder.variant().unwrap().as_u64(), Some(99));
        assert!(decoder.is_finished());
    }

    #[test]
    fn a_failing_writer_inside_a_variant_reports_its_error() {
        let mut encoder = Encoder::new();
        let result = encoder.variant("u", |_| Err(DbusError::LimitExceeded("test")));
        assert!(matches!(result, Err(DbusError::LimitExceeded("test"))));
    }
}
