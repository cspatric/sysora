use crate::error::DecodeError;

const MAX_FIELD_NUMBER: u64 = (1 << 29) - 1;

#[derive(Debug, Default)]
pub(crate) struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn into_bytes(self) -> Vec<u8> {
        self.buf
    }

    fn varint(&mut self, mut value: u64) {
        while value >= 0x80 {
            self.buf.push(u8::try_from(value & 0x7f).unwrap_or(0) | 0x80);
            value >>= 7;
        }
        self.buf.push(u8::try_from(value).unwrap_or(0));
    }

    fn key(&mut self, field: u32, wire: u8) {
        self.varint((u64::from(field) << 3) | u64::from(wire));
    }

    pub(crate) fn uint(&mut self, field: u32, value: u64) {
        if value != 0 {
            self.key(field, 0);
            self.varint(value);
        }
    }

    pub(crate) fn boolean(&mut self, field: u32, value: bool) {
        if value {
            self.uint(field, 1);
        }
    }

    pub(crate) fn bytes(&mut self, field: u32, value: &[u8]) {
        if !value.is_empty() {
            self.element(field, value);
        }
    }

    pub(crate) fn string(&mut self, field: u32, value: &str) {
        self.bytes(field, value.as_bytes());
    }

    pub(crate) fn element(&mut self, field: u32, value: &[u8]) {
        self.key(field, 2);
        self.varint(u64::try_from(value.len()).unwrap_or(u64::MAX));
        self.buf.extend_from_slice(value);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Value<'a> {
    Varint(u64),
    Fixed64,
    Fixed32,
    Len(&'a [u8]),
}

#[derive(Debug)]
pub(crate) struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn take(&mut self, len: usize, what: &'static str) -> Result<&'a [u8], DecodeError> {
        if len > self.data.len() - self.pos {
            return Err(DecodeError::Truncated { what });
        }
        let slice = &self.data[self.pos..self.pos + len];
        self.pos += len;
        Ok(slice)
    }

    fn varint(&mut self, what: &'static str) -> Result<u64, DecodeError> {
        let mut value: u64 = 0;
        for index in 0..10u32 {
            let byte = *self.data.get(self.pos).ok_or(DecodeError::Truncated { what })?;
            self.pos += 1;
            let payload = u64::from(byte & 0x7f);
            if index == 9 && payload > 1 {
                return Err(DecodeError::BadVarint);
            }
            value |= payload << (7 * index);
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(DecodeError::BadVarint)
    }

    pub(crate) fn next_field(&mut self) -> Result<Option<(u32, Value<'a>)>, DecodeError> {
        if self.pos >= self.data.len() {
            return Ok(None);
        }
        let key = self.varint("field key")?;
        let wire = u8::try_from(key & 7).map_err(|_| DecodeError::BadVarint)?;
        let number = key >> 3;
        if number == 0 || number > MAX_FIELD_NUMBER {
            return Err(DecodeError::BadFieldNumber(number));
        }
        let field = u32::try_from(number).map_err(|_| DecodeError::BadFieldNumber(number))?;
        let value = match wire {
            0 => Value::Varint(self.varint("varint value")?),
            1 => {
                self.take(8, "fixed64 value")?;
                Value::Fixed64
            }
            2 => {
                let len = self.varint("length prefix")?;
                let len = usize::try_from(len)
                    .map_err(|_| DecodeError::Truncated { what: "length-delimited value" })?;
                Value::Len(self.take(len, "length-delimited value")?)
            }
            5 => {
                self.take(4, "fixed32 value")?;
                Value::Fixed32
            }
            other => return Err(DecodeError::UnsupportedWireType(other)),
        };
        Ok(Some((field, value)))
    }
}

#[derive(Debug)]
pub(crate) struct Budget {
    limit: usize,
    used: usize,
}

impl Budget {
    pub(crate) fn new(limit: usize) -> Self {
        Self { limit, used: 0 }
    }

    pub(crate) fn charge(&mut self, bytes: usize) -> Result<(), DecodeError> {
        let used = self.used.saturating_add(bytes);
        if used > self.limit {
            return Err(DecodeError::BudgetExceeded { budget: self.limit });
        }
        self.used = used;
        Ok(())
    }
}

impl<'a> Value<'a> {
    pub(crate) fn uint64(self, field: &'static str) -> Result<u64, DecodeError> {
        match self {
            Value::Varint(value) => Ok(value),
            _ => Err(DecodeError::WireTypeMismatch { field, expected: "varint" }),
        }
    }

    pub(crate) fn uint32(self, field: &'static str) -> Result<u32, DecodeError> {
        u32::try_from(self.uint64(field)?).map_err(|_| DecodeError::OutOfRange { field })
    }

    pub(crate) fn boolean(self, field: &'static str) -> Result<bool, DecodeError> {
        Ok(self.uint64(field)? != 0)
    }

    pub(crate) fn slice(self, field: &'static str) -> Result<&'a [u8], DecodeError> {
        match self {
            Value::Len(bytes) => Ok(bytes),
            _ => Err(DecodeError::WireTypeMismatch { field, expected: "length-delimited" }),
        }
    }

    pub(crate) fn string(
        self,
        field: &'static str,
        max: usize,
        budget: &mut Budget,
    ) -> Result<String, DecodeError> {
        let bytes = self.slice(field)?;
        if bytes.len() > max {
            return Err(DecodeError::FieldTooLong { field, len: bytes.len(), max });
        }
        let text = std::str::from_utf8(bytes).map_err(|_| DecodeError::InvalidUtf8 { field })?;
        budget.charge(text.len())?;
        Ok(text.to_owned())
    }

    pub(crate) fn bytes(
        self,
        field: &'static str,
        max: usize,
        budget: &mut Budget,
    ) -> Result<Vec<u8>, DecodeError> {
        let bytes = self.slice(field)?;
        if bytes.len() > max {
            return Err(DecodeError::FieldTooLong { field, len: bytes.len(), max });
        }
        budget.charge(bytes.len())?;
        Ok(bytes.to_vec())
    }
}
