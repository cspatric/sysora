#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Byte(u8),
    Boolean(bool),
    Int16(i16),
    Uint16(u16),
    Int32(i32),
    Uint32(u32),
    Int64(i64),
    Uint64(u64),
    Double(f64),
    String(String),
    ObjectPath(String),
    Signature(String),
    Bytes(Vec<u8>),
    Array(Vec<Value>),
    Struct(Vec<Value>),
    DictEntry(Box<Value>, Box<Value>),
    Variant(Box<Value>),
}

impl Value {
    pub fn peel(&self) -> &Self {
        let mut current = self;
        while let Self::Variant(inner) = current {
            current = inner;
        }
        current
    }

    pub fn as_str(&self) -> Option<&str> {
        match self.peel() {
            Self::String(text) | Self::ObjectPath(text) | Self::Signature(text) => Some(text),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self.peel() {
            Self::Byte(value) => Some(u64::from(*value)),
            Self::Uint16(value) => Some(u64::from(*value)),
            Self::Uint32(value) => Some(u64::from(*value)),
            Self::Uint64(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self.peel() {
            Self::Int16(value) => Some(i64::from(*value)),
            Self::Int32(value) => Some(i64::from(*value)),
            Self::Int64(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self.peel() {
            Self::Boolean(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self.peel() {
            Self::Double(value) => Some(*value),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Value;

    #[test]
    fn accessors_see_through_variants_and_refuse_other_types() {
        let wrapped = Value::Variant(Box::new(Value::Variant(Box::new(Value::Uint32(7)))));
        assert_eq!(wrapped.as_u64(), Some(7));
        assert_eq!(wrapped.as_str(), None);
        assert_eq!(wrapped.as_i64(), None);
        assert_eq!(Value::String("a".to_owned()).as_str(), Some("a"));
        assert_eq!(Value::ObjectPath("/a".to_owned()).as_str(), Some("/a"));
        assert_eq!(Value::Int32(-3).as_i64(), Some(-3));
        assert_eq!(Value::Int32(-3).as_u64(), None);
        assert_eq!(Value::Boolean(true).as_bool(), Some(true));
        assert_eq!(Value::Double(1.5).as_f64(), Some(1.5));
        assert_eq!(Value::Byte(1).as_f64(), None);
    }
}
