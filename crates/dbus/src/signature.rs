use crate::error::DbusError;

pub const MAX_SIGNATURE_BYTES: usize = 255;
pub const MAX_ARRAY_DEPTH: usize = 32;
pub const MAX_STRUCT_DEPTH: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Type {
    Byte,
    Boolean,
    Int16,
    Uint16,
    Int32,
    Uint32,
    Int64,
    Uint64,
    Double,
    String,
    ObjectPath,
    Signature,
    UnixFd,
    Variant,
    Array(Box<Type>),
    Struct(Vec<Type>),
    DictEntry(Box<Type>, Box<Type>),
}

impl Type {
    pub fn alignment(&self) -> usize {
        match self {
            Self::Byte | Self::Signature | Self::Variant => 1,
            Self::Int16 | Self::Uint16 => 2,
            Self::Boolean
            | Self::Int32
            | Self::Uint32
            | Self::String
            | Self::ObjectPath
            | Self::UnixFd
            | Self::Array(_) => 4,
            Self::Int64 | Self::Uint64 | Self::Double | Self::Struct(_) | Self::DictEntry(..) => 8,
        }
    }

    pub fn is_basic(&self) -> bool {
        !matches!(self, Self::Variant | Self::Array(_) | Self::Struct(_) | Self::DictEntry(..))
    }

    pub fn signature(&self) -> String {
        let mut text = String::new();
        self.write_signature(&mut text);
        text
    }

    fn write_signature(&self, text: &mut String) {
        match self {
            Self::Byte => text.push('y'),
            Self::Boolean => text.push('b'),
            Self::Int16 => text.push('n'),
            Self::Uint16 => text.push('q'),
            Self::Int32 => text.push('i'),
            Self::Uint32 => text.push('u'),
            Self::Int64 => text.push('x'),
            Self::Uint64 => text.push('t'),
            Self::Double => text.push('d'),
            Self::String => text.push('s'),
            Self::ObjectPath => text.push('o'),
            Self::Signature => text.push('g'),
            Self::UnixFd => text.push('h'),
            Self::Variant => text.push('v'),
            Self::Array(element) => {
                text.push('a');
                element.write_signature(text);
            }
            Self::Struct(members) => {
                text.push('(');
                for member in members {
                    member.write_signature(text);
                }
                text.push(')');
            }
            Self::DictEntry(key, value) => {
                text.push('{');
                key.write_signature(text);
                value.write_signature(text);
                text.push('}');
            }
        }
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.position).copied()
    }

    fn next(&mut self) -> Result<u8, DbusError> {
        let byte = self.peek().ok_or_else(|| DbusError::malformed("signature ends early"))?;
        self.position += 1;
        Ok(byte)
    }

    fn complete(&mut self, arrays: usize, structs: usize) -> Result<Type, DbusError> {
        let code = self.next()?;
        Ok(match code {
            b'y' => Type::Byte,
            b'b' => Type::Boolean,
            b'n' => Type::Int16,
            b'q' => Type::Uint16,
            b'i' => Type::Int32,
            b'u' => Type::Uint32,
            b'x' => Type::Int64,
            b't' => Type::Uint64,
            b'd' => Type::Double,
            b's' => Type::String,
            b'o' => Type::ObjectPath,
            b'g' => Type::Signature,
            b'h' => Type::UnixFd,
            b'v' => Type::Variant,
            b'a' => self.array(arrays, structs)?,
            b'(' => self.structure(arrays, structs)?,
            other => {
                return Err(DbusError::malformed(format!(
                    "signature has the unexpected character {:?}",
                    char::from(other)
                )));
            }
        })
    }

    fn array(&mut self, arrays: usize, structs: usize) -> Result<Type, DbusError> {
        if arrays + 1 > MAX_ARRAY_DEPTH {
            return Err(DbusError::LimitExceeded("array nesting in a signature"));
        }
        if self.peek() != Some(b'{') {
            return Ok(Type::Array(Box::new(self.complete(arrays + 1, structs)?)));
        }
        self.position += 1;
        if structs + 1 > MAX_STRUCT_DEPTH {
            return Err(DbusError::LimitExceeded("struct nesting in a signature"));
        }
        let key = self.complete(arrays + 1, structs + 1)?;
        if !key.is_basic() {
            return Err(DbusError::malformed("a dictionary key must be a basic type"));
        }
        let value = self.complete(arrays + 1, structs + 1)?;
        if self.next()? != b'}' {
            return Err(DbusError::malformed("a dictionary entry has two types"));
        }
        Ok(Type::Array(Box::new(Type::DictEntry(Box::new(key), Box::new(value)))))
    }

    fn structure(&mut self, arrays: usize, structs: usize) -> Result<Type, DbusError> {
        if structs + 1 > MAX_STRUCT_DEPTH {
            return Err(DbusError::LimitExceeded("struct nesting in a signature"));
        }
        let mut members = Vec::new();
        while self.peek() != Some(b')') {
            members.push(self.complete(arrays, structs + 1)?);
        }
        self.position += 1;
        if members.is_empty() {
            return Err(DbusError::malformed("a struct has no members"));
        }
        Ok(Type::Struct(members))
    }
}

pub fn parse_signature(text: &str) -> Result<Vec<Type>, DbusError> {
    if text.len() > MAX_SIGNATURE_BYTES {
        return Err(DbusError::LimitExceeded("signature length"));
    }
    let mut parser = Parser { bytes: text.as_bytes(), position: 0 };
    let mut types = Vec::new();
    while parser.position < parser.bytes.len() {
        types.push(parser.complete(0, 0)?);
    }
    Ok(types)
}

pub fn parse_single(text: &str) -> Result<Type, DbusError> {
    let mut types = parse_signature(text)?;
    match (types.pop(), types.is_empty()) {
        (Some(single), true) => Ok(single),
        _ => Err(DbusError::malformed("a variant must hold exactly one complete type")),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_ARRAY_DEPTH, MAX_SIGNATURE_BYTES, MAX_STRUCT_DEPTH, Type, parse_signature, parse_single,
    };

    #[test]
    fn the_signature_of_list_units_parses_and_prints_back() {
        let types = parse_signature("a(ssssssouso)").unwrap();
        assert_eq!(types.len(), 1);
        assert_eq!(types[0].signature(), "a(ssssssouso)");
        assert_eq!(types[0].alignment(), 4);
        let Type::Array(element) = &types[0] else { panic!("not an array") };
        assert_eq!(element.alignment(), 8);
    }

    #[test]
    fn every_basic_type_has_the_alignment_of_the_specification() {
        let expected = [
            ("y", 1),
            ("g", 1),
            ("v", 1),
            ("n", 2),
            ("q", 2),
            ("b", 4),
            ("i", 4),
            ("u", 4),
            ("s", 4),
            ("o", 4),
            ("h", 4),
            ("ay", 4),
            ("x", 8),
            ("t", 8),
            ("d", 8),
            ("(y)", 8),
        ];
        for (text, alignment) in expected {
            assert_eq!(parse_single(text).unwrap().alignment(), alignment, "{text}");
        }
    }

    #[test]
    fn dictionaries_are_arrays_of_entries_with_a_basic_key() {
        let dictionary = parse_single("a{sv}").unwrap();
        assert_eq!(dictionary.signature(), "a{sv}");
        assert!(parse_signature("a{(s)v}").is_err());
        assert!(parse_signature("a{vs}").is_err());
        assert!(parse_signature("{sv}").is_err());
        assert!(parse_signature("a{s}").is_err());
        assert!(parse_signature("a{sss}").is_err());
    }

    #[test]
    fn malformed_signatures_are_refused() {
        for text in ["a", "(", ")", "()", "(s", "z", "a(", "ss)", "{"] {
            assert!(parse_signature(text).is_err(), "{text}");
        }
        assert!(parse_single("").is_err());
        assert!(parse_single("ss").is_err());
        assert!(parse_single("s").is_ok());
    }

    #[test]
    fn nesting_and_length_are_bounded() {
        let arrays = format!("{}y", "a".repeat(MAX_ARRAY_DEPTH));
        assert!(parse_signature(&arrays).is_ok());
        let too_many = format!("{}y", "a".repeat(MAX_ARRAY_DEPTH + 1));
        assert!(parse_signature(&too_many).is_err());
        let structs = format!("{}y{}", "(".repeat(MAX_STRUCT_DEPTH), ")".repeat(MAX_STRUCT_DEPTH));
        assert!(parse_signature(&structs).is_ok());
        let deeper =
            format!("{}y{}", "(".repeat(MAX_STRUCT_DEPTH + 1), ")".repeat(MAX_STRUCT_DEPTH + 1));
        assert!(parse_signature(&deeper).is_err());
        assert!(parse_signature(&"y".repeat(MAX_SIGNATURE_BYTES)).is_ok());
        assert!(parse_signature(&"y".repeat(MAX_SIGNATURE_BYTES + 1)).is_err());
    }
}
