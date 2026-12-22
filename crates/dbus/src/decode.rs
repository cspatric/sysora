use crate::error::DbusError;
use crate::signature::{Type, parse_signature, parse_single};
use crate::value::Value;

pub const MAX_ARRAY_BYTES: u32 = 64 * 1024 * 1024;
pub const MAX_VALUE_NODES: usize = 65_536;
const MAX_CONTAINER_DEPTH: usize = 64;
const MAX_VARIANT_DEPTH: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Endian {
    Little,
    Big,
}

impl Endian {
    pub fn from_marker(byte: u8) -> Option<Self> {
        match byte {
            b'l' => Some(Self::Little),
            b'B' => Some(Self::Big),
            _ => None,
        }
    }
}

pub fn valid_object_path(text: &str) -> bool {
    if text == "/" {
        return true;
    }
    let Some(rest) = text.strip_prefix('/') else { return false };
    rest.split('/').all(|element| {
        !element.is_empty()
            && element.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    })
}

#[derive(Clone, Copy, Debug)]
pub struct ArrayCursor {
    end: usize,
}

#[derive(Debug)]
pub struct Decoder<'a> {
    data: &'a [u8],
    position: usize,
    endian: Endian,
    nodes_left: usize,
    depth: usize,
    variants: usize,
}

impl<'a> Decoder<'a> {
    pub fn new(data: &'a [u8], endian: Endian) -> Self {
        Self::at(data, 0, endian)
    }

    pub fn at(data: &'a [u8], position: usize, endian: Endian) -> Self {
        Self { data, position, endian, nodes_left: MAX_VALUE_NODES, depth: 0, variants: 0 }
    }

    pub fn position(&self) -> usize {
        self.position
    }

    pub fn is_finished(&self) -> bool {
        self.position == self.data.len()
    }

    pub fn align(&mut self, boundary: usize) -> Result<(), DbusError> {
        let padding = (boundary - self.position % boundary) % boundary;
        let bytes = self.take(padding)?;
        if bytes.iter().any(|byte| *byte != 0) {
            return Err(DbusError::malformed("padding is not zero"));
        }
        Ok(())
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8], DbusError> {
        let end = self
            .position
            .checked_add(length)
            .filter(|end| *end <= self.data.len())
            .ok_or_else(|| DbusError::malformed("the message ends inside a value"))?;
        let slice = &self.data[self.position..end];
        self.position = end;
        Ok(slice)
    }

    fn fixed<const N: usize>(&mut self) -> Result<[u8; N], DbusError> {
        self.align(N)?;
        let bytes = self.take(N)?;
        let mut array = [0_u8; N];
        array.copy_from_slice(bytes);
        Ok(array)
    }

    pub fn u8(&mut self) -> Result<u8, DbusError> {
        let bytes = self.take(1)?;
        Ok(bytes[0])
    }

    pub fn u16(&mut self) -> Result<u16, DbusError> {
        let bytes = self.fixed::<2>()?;
        Ok(match self.endian {
            Endian::Little => u16::from_le_bytes(bytes),
            Endian::Big => u16::from_be_bytes(bytes),
        })
    }

    pub fn u32(&mut self) -> Result<u32, DbusError> {
        let bytes = self.fixed::<4>()?;
        Ok(match self.endian {
            Endian::Little => u32::from_le_bytes(bytes),
            Endian::Big => u32::from_be_bytes(bytes),
        })
    }

    pub fn u64(&mut self) -> Result<u64, DbusError> {
        let bytes = self.fixed::<8>()?;
        Ok(match self.endian {
            Endian::Little => u64::from_le_bytes(bytes),
            Endian::Big => u64::from_be_bytes(bytes),
        })
    }

    pub fn i16(&mut self) -> Result<i16, DbusError> {
        Ok(i16::from_ne_bytes(self.u16()?.to_ne_bytes()))
    }

    pub fn i32(&mut self) -> Result<i32, DbusError> {
        Ok(i32::from_ne_bytes(self.u32()?.to_ne_bytes()))
    }

    pub fn i64(&mut self) -> Result<i64, DbusError> {
        Ok(i64::from_ne_bytes(self.u64()?.to_ne_bytes()))
    }

    pub fn f64(&mut self) -> Result<f64, DbusError> {
        Ok(f64::from_bits(self.u64()?))
    }

    pub fn boolean(&mut self) -> Result<bool, DbusError> {
        match self.u32()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(DbusError::malformed(format!("{other} is not a boolean"))),
        }
    }

    pub fn string(&mut self) -> Result<&'a str, DbusError> {
        let length =
            usize::try_from(self.u32()?).map_err(|_| DbusError::LimitExceeded("string length"))?;
        let bytes = self.take(length)?;
        if self.u8()? != 0 {
            return Err(DbusError::malformed("a string is not terminated"));
        }
        let text = std::str::from_utf8(bytes)
            .map_err(|_| DbusError::malformed("a string is not UTF-8"))?;
        if text.contains('\0') {
            return Err(DbusError::malformed("a string contains a NUL byte"));
        }
        Ok(text)
    }

    pub fn object_path(&mut self) -> Result<&'a str, DbusError> {
        let text = self.string()?;
        if !valid_object_path(text) {
            return Err(DbusError::malformed("an object path is not valid"));
        }
        Ok(text)
    }

    pub fn signature(&mut self) -> Result<&'a str, DbusError> {
        let length = usize::from(self.u8()?);
        let bytes = self.take(length)?;
        if self.u8()? != 0 {
            return Err(DbusError::malformed("a signature is not terminated"));
        }
        let text = std::str::from_utf8(bytes)
            .map_err(|_| DbusError::malformed("a signature is not UTF-8"))?;
        parse_signature(text)?;
        Ok(text)
    }

    pub fn array(&mut self, element_alignment: usize) -> Result<ArrayCursor, DbusError> {
        let length = self.u32()?;
        if length > MAX_ARRAY_BYTES {
            return Err(DbusError::LimitExceeded("array length"));
        }
        self.align(element_alignment)?;
        let length =
            usize::try_from(length).map_err(|_| DbusError::LimitExceeded("array length"))?;
        let end = self
            .position
            .checked_add(length)
            .filter(|end| *end <= self.data.len())
            .ok_or_else(|| DbusError::malformed("an array is longer than the message"))?;
        Ok(ArrayCursor { end })
    }

    pub fn has_more(&self, cursor: ArrayCursor) -> bool {
        self.position < cursor.end
    }

    pub fn finish_array(&self, cursor: ArrayCursor) -> Result<(), DbusError> {
        if self.position == cursor.end {
            Ok(())
        } else {
            Err(DbusError::malformed("an element crosses the end of its array"))
        }
    }

    fn spend_node(&mut self) -> Result<(), DbusError> {
        self.nodes_left = self
            .nodes_left
            .checked_sub(1)
            .ok_or(DbusError::LimitExceeded("values in one message"))?;
        Ok(())
    }

    fn descend(&mut self) -> Result<(), DbusError> {
        self.depth += 1;
        if self.depth > MAX_CONTAINER_DEPTH {
            return Err(DbusError::LimitExceeded("container nesting"));
        }
        Ok(())
    }

    pub fn variant(&mut self) -> Result<Value, DbusError> {
        self.variants += 1;
        if self.variants > MAX_VARIANT_DEPTH {
            return Err(DbusError::LimitExceeded("variant nesting"));
        }
        let kind = parse_single(self.signature()?)?;
        let value = self.value(&kind)?;
        self.variants -= 1;
        Ok(value)
    }

    pub fn value(&mut self, kind: &Type) -> Result<Value, DbusError> {
        self.spend_node()?;
        Ok(match kind {
            Type::Byte => Value::Byte(self.u8()?),
            Type::Boolean => Value::Boolean(self.boolean()?),
            Type::Int16 => Value::Int16(self.i16()?),
            Type::Uint16 => Value::Uint16(self.u16()?),
            Type::Int32 => Value::Int32(self.i32()?),
            Type::Uint32 => Value::Uint32(self.u32()?),
            Type::Int64 => Value::Int64(self.i64()?),
            Type::Uint64 => Value::Uint64(self.u64()?),
            Type::Double => Value::Double(self.f64()?),
            Type::String => Value::String(self.string()?.to_owned()),
            Type::ObjectPath => Value::ObjectPath(self.object_path()?.to_owned()),
            Type::Signature => Value::Signature(self.signature()?.to_owned()),
            Type::UnixFd => {
                return Err(DbusError::malformed("file descriptors are not supported"));
            }
            Type::Variant => {
                self.descend()?;
                let inner = self.variant()?;
                self.depth -= 1;
                Value::Variant(Box::new(inner))
            }
            Type::Array(element) => self.array_value(element)?,
            Type::Struct(members) => {
                self.descend()?;
                self.align(8)?;
                let mut values = Vec::with_capacity(members.len());
                for member in members {
                    values.push(self.value(member)?);
                }
                self.depth -= 1;
                Value::Struct(values)
            }
            Type::DictEntry(key, value) => {
                self.descend()?;
                self.align(8)?;
                let key = self.value(key)?;
                let value = self.value(value)?;
                self.depth -= 1;
                Value::DictEntry(Box::new(key), Box::new(value))
            }
        })
    }

    fn array_value(&mut self, element: &Type) -> Result<Value, DbusError> {
        self.descend()?;
        let cursor = self.array(element.alignment())?;
        let value = if *element == Type::Byte {
            let length = cursor.end - self.position;
            Value::Bytes(self.take(length)?.to_vec())
        } else {
            let mut values = Vec::new();
            while self.has_more(cursor) {
                values.push(self.value(element)?);
            }
            Value::Array(values)
        };
        self.finish_array(cursor)?;
        self.depth -= 1;
        Ok(value)
    }

    pub fn values(&mut self, kinds: &[Type]) -> Result<Vec<Value>, DbusError> {
        let mut values = Vec::with_capacity(kinds.len());
        for kind in kinds {
            values.push(self.value(kind)?);
        }
        if !self.is_finished() {
            return Err(DbusError::malformed("a body has bytes after its last value"));
        }
        Ok(values)
    }
}

#[cfg(test)]
mod tests {
    use super::{Decoder, Endian, MAX_ARRAY_BYTES, MAX_VALUE_NODES, valid_object_path};
    use crate::error::DbusError;
    use crate::signature::{Type, parse_signature, parse_single};
    use crate::value::Value;

    fn le(data: &[u8]) -> Decoder<'_> {
        Decoder::new(data, Endian::Little)
    }

    #[test]
    fn integers_are_read_in_the_byte_order_of_the_message() {
        assert_eq!(le(&[1, 0, 0, 0]).u32().unwrap(), 1);
        assert_eq!(Decoder::new(&[0, 0, 0, 1], Endian::Big).u32().unwrap(), 1);
        assert_eq!(le(&[0xff, 0xff]).i16().unwrap(), -1);
        assert_eq!(le(&[0xfe, 0xff, 0xff, 0xff]).i32().unwrap(), -2);
        assert_eq!(le(&[1, 0, 0, 0, 0, 0, 0, 0]).u64().unwrap(), 1);
        assert_eq!(le(&[0, 0, 0, 0, 0, 0, 0xf0, 0x3f]).f64().unwrap(), 1.0);
        assert_eq!(Endian::from_marker(b'l'), Some(Endian::Little));
        assert_eq!(Endian::from_marker(b'B'), Some(Endian::Big));
        assert_eq!(Endian::from_marker(b'x'), None);
    }

    #[test]
    fn values_are_aligned_to_their_natural_boundary_with_zero_padding() {
        let mut decoder = le(&[7, 0, 0, 0, 9, 0, 0, 0]);
        assert_eq!(decoder.u8().unwrap(), 7);
        assert_eq!(decoder.u32().unwrap(), 9);
        assert!(decoder.is_finished());
        let mut dirty = le(&[7, 1, 0, 0, 9, 0, 0, 0]);
        dirty.u8().unwrap();
        assert!(dirty.u32().is_err());
    }

    #[test]
    fn booleans_are_zero_or_one() {
        assert!(!le(&[0, 0, 0, 0]).boolean().unwrap());
        assert!(le(&[1, 0, 0, 0]).boolean().unwrap());
        assert!(le(&[2, 0, 0, 0]).boolean().is_err());
    }

    #[test]
    fn strings_need_their_terminator_utf8_and_no_embedded_nul() {
        assert_eq!(le(&[2, 0, 0, 0, b'h', b'i', 0]).string().unwrap(), "hi");
        assert!(le(&[2, 0, 0, 0, b'h', b'i', 1]).string().is_err());
        assert!(le(&[2, 0, 0, 0, 0xff, 0xfe, 0]).string().is_err());
        assert!(le(&[2, 0, 0, 0, b'a', 0, 0]).string().is_err());
        assert!(le(&[9, 0, 0, 0, b'h', 0]).string().is_err());
        assert!(le(&[0xff, 0xff, 0xff, 0xff]).string().is_err());
    }

    #[test]
    fn object_paths_follow_the_specification() {
        for good in ["/", "/a", "/org/freedesktop/systemd1/unit/ssh_2eservice"] {
            assert!(valid_object_path(good), "{good}");
        }
        for bad in ["", "a", "//", "/a/", "/a//b", "/a-b", "/a b", "/é"] {
            assert!(!valid_object_path(bad), "{bad}");
        }
        assert!(le(&[2, 0, 0, 0, b'/', b'x', 0]).object_path().is_ok());
        assert!(le(&[2, 0, 0, 0, b'x', b'x', 0]).object_path().is_err());
    }

    #[test]
    fn signatures_are_validated_when_they_are_read() {
        assert_eq!(le(&[2, b'a', b's', 0]).signature().unwrap(), "as");
        assert!(le(&[2, b'a', b'z', 0]).signature().is_err());
        assert!(le(&[1, b's', 1]).signature().is_err());
    }

    #[test]
    fn an_array_is_aligned_even_when_it_is_empty() {
        let mut decoder = le(&[0, 0, 0, 0, 0, 0, 0, 0]);
        let cursor = decoder.array(8).unwrap();
        assert!(!decoder.has_more(cursor));
        decoder.finish_array(cursor).unwrap();
        assert!(decoder.is_finished());
    }

    #[test]
    fn an_array_longer_than_the_message_or_the_limit_is_refused() {
        assert!(matches!(le(&[16, 0, 0, 0, 1, 2]).array(1), Err(DbusError::Malformed(_))));
        let huge = (MAX_ARRAY_BYTES + 1).to_le_bytes();
        assert!(matches!(le(&huge).array(1), Err(DbusError::LimitExceeded(_))));
        assert!(matches!(le(&[0xff; 4]).array(1), Err(DbusError::LimitExceeded(_))));
    }

    #[test]
    fn an_element_that_crosses_the_end_of_its_array_is_refused() {
        let mut decoder = le(&[3, 0, 0, 0, 1, 0, 0, 0, 5, 0, 0, 0]);
        let cursor = decoder.array(4).unwrap();
        decoder.u32().unwrap();
        assert!(decoder.finish_array(cursor).is_err());
    }

    #[test]
    fn variants_decode_to_their_inner_value() {
        let data = [1, b'u', 0, 0, 42, 0, 0, 0];
        let value = le(&data).variant().unwrap();
        assert_eq!(value, Value::Uint32(42));
        let text = [1, b's', 0, 0, 2, 0, 0, 0, b'o', b'k', 0];
        assert_eq!(le(&text).variant().unwrap().as_str(), Some("ok"));
    }

    #[test]
    fn nested_variants_stop_at_the_limit() {
        let mut data = Vec::new();
        for _ in 0..40 {
            data.extend_from_slice(&[1, b'v', 0]);
        }
        data.extend_from_slice(&[1, b'y', 0, 5]);
        let error = le(&data).variant().unwrap_err();
        assert!(matches!(error, DbusError::LimitExceeded(_)), "{error}");
    }

    #[test]
    fn byte_arrays_are_one_value_and_other_arrays_spend_the_node_budget() {
        let data = vec![4, 0, 0, 0, 1, 2, 3, 4];
        let kind = parse_single("ay").unwrap();
        assert_eq!(le(&data).value(&kind).unwrap(), Value::Bytes(vec![1, 2, 3, 4]));
        let bytes = (MAX_VALUE_NODES + 1) * 2;
        let mut wide = u32::try_from(bytes).unwrap().to_le_bytes().to_vec();
        wide.extend(std::iter::repeat_n(0_u8, bytes));
        let kind = parse_single("an").unwrap();
        assert!(matches!(le(&wide).value(&kind), Err(DbusError::LimitExceeded(_))));
        let mut within = u32::try_from(MAX_VALUE_NODES / 2 * 2).unwrap().to_le_bytes().to_vec();
        within.extend(std::iter::repeat_n(0_u8, MAX_VALUE_NODES / 2 * 2));
        assert!(le(&within).value(&kind).is_ok());
    }

    #[test]
    fn structs_and_dictionaries_decode_with_their_alignment() {
        let kind = parse_single("a{sv}").unwrap();
        let mut data = Vec::new();
        data.extend_from_slice(&0_u32.to_le_bytes());
        data.extend_from_slice(&[0; 4]);
        let value = le(&data).value(&kind).unwrap();
        assert_eq!(value, Value::Array(Vec::new()));
        let mut entry = vec![0, 0, 0, 0, 0, 0, 0, 0];
        entry.extend_from_slice(&[1, 0, 0, 0, b'k', 0, 1, b'y', 0, 9]);
        let length = u32::try_from(entry.len() - 8).unwrap();
        entry[..4].copy_from_slice(&length.to_le_bytes());
        let decoded = le(&entry).value(&kind).unwrap();
        let Value::Array(items) = decoded else { panic!("not an array") };
        assert_eq!(items.len(), 1);
        let Value::DictEntry(key, value) = &items[0] else { panic!("not an entry") };
        assert_eq!(key.as_str(), Some("k"));
        assert_eq!(value.as_u64(), Some(9));
    }

    #[test]
    fn file_descriptors_are_refused() {
        assert!(le(&[0, 0, 0, 0]).value(&Type::UnixFd).is_err());
    }

    #[test]
    fn a_body_with_trailing_bytes_is_refused() {
        let kinds = parse_signature("y").unwrap();
        assert!(le(&[1]).values(&kinds).is_ok());
        assert!(le(&[1, 2]).values(&kinds).is_err());
    }

    #[test]
    fn no_prefix_of_a_valid_body_decodes_and_none_panics() {
        let kinds = parse_signature("sa(su)v").unwrap();
        let mut data = Vec::new();
        data.extend_from_slice(&[2, 0, 0, 0, b'h', b'i', 0, 0]);
        data.extend_from_slice(&[28, 0, 0, 0, 0, 0, 0, 0]);
        data.extend_from_slice(&[1, 0, 0, 0, b'a', 0, 0, 0, 5, 0, 0, 0]);
        data.extend_from_slice(&[0, 0, 0, 0]);
        data.extend_from_slice(&[1, 0, 0, 0, b'b', 0, 0, 0, 6, 0, 0, 0]);
        data.extend_from_slice(&[1, b'y', 0, 4]);
        assert!(le(&data).values(&kinds).is_ok());
        for cut in 0..data.len() {
            assert!(le(&data[..cut]).values(&kinds).is_err(), "cut at {cut}");
        }
    }
}
