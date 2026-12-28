use crate::decode::{Decoder, Endian};
use crate::encode::Encoder;
use crate::error::DbusError;
use crate::signature::{parse_signature, parse_single};
use crate::value::Value;

pub const FIXED_HEADER_BYTES: usize = 16;
pub const MAX_FIELDS_BYTES: usize = 16 * 1024;
pub const MAX_NAME_BYTES: usize = 255;
const PROTOCOL_VERSION: u8 = 1;
const MAX_ERROR_TEXT_BYTES: usize = 256;

const FIELD_PATH: u8 = 1;
const FIELD_INTERFACE: u8 = 2;
const FIELD_MEMBER: u8 = 3;
const FIELD_ERROR_NAME: u8 = 4;
const FIELD_REPLY_SERIAL: u8 = 5;
const FIELD_DESTINATION: u8 = 6;
const FIELD_SENDER: u8 = 7;
const FIELD_SIGNATURE: u8 = 8;
const FIELD_UNIX_FDS: u8 = 9;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageKind {
    MethodCall,
    MethodReturn,
    Error,
    Signal,
}

impl MessageKind {
    fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::MethodCall),
            2 => Some(Self::MethodReturn),
            3 => Some(Self::Error),
            4 => Some(Self::Signal),
            _ => None,
        }
    }

    pub const fn code(self) -> u8 {
        match self {
            Self::MethodCall => 1,
            Self::MethodReturn => 2,
            Self::Error => 3,
            Self::Signal => 4,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fields {
    pub path: Option<String>,
    pub interface: Option<String>,
    pub member: Option<String>,
    pub error_name: Option<String>,
    pub reply_serial: Option<u32>,
    pub destination: Option<String>,
    pub sender: Option<String>,
    pub signature: String,
}

fn widen(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub endian: Endian,
    pub kind: MessageKind,
    pub flags: u8,
    pub body_len: usize,
    pub serial: u32,
    pub fields_len: usize,
    pub total: usize,
}

impl Frame {
    pub fn parse(first: &[u8; FIXED_HEADER_BYTES], max_total: usize) -> Result<Self, DbusError> {
        let endian = Endian::from_marker(first[0])
            .ok_or_else(|| DbusError::malformed("the byte order marker is not l or B"))?;
        let kind = MessageKind::from_code(first[1])
            .ok_or_else(|| DbusError::malformed(format!("unknown message type {}", first[1])))?;
        if first[3] != PROTOCOL_VERSION {
            return Err(DbusError::malformed(format!("protocol version {}", first[3])));
        }
        let mut decoder = Decoder::at(first, 4, endian);
        let body_len = decoder.u32()?;
        let serial = decoder.u32()?;
        let fields_len = decoder.u32()?;
        if serial == 0 {
            return Err(DbusError::malformed("the serial is zero"));
        }
        let fields_len = usize::try_from(fields_len)
            .map_err(|_| DbusError::LimitExceeded("header fields length"))?;
        if fields_len > MAX_FIELDS_BYTES {
            return Err(DbusError::LimitExceeded("header fields length"));
        }
        let header = widen(FIXED_HEADER_BYTES) + widen(fields_len);
        let padded = header.div_ceil(8) * 8;
        let total = padded + u64::from(body_len);
        if total > widen(max_total) {
            return Err(DbusError::MessageTooLarge { size: total, limit: max_total });
        }
        Ok(Self {
            endian,
            kind,
            flags: first[2],
            body_len: usize::try_from(body_len)
                .map_err(|_| DbusError::LimitExceeded("body length"))?,
            serial,
            fields_len,
            total: usize::try_from(total)
                .map_err(|_| DbusError::LimitExceeded("message length"))?,
        })
    }

    pub fn body_offset(&self) -> usize {
        self.total - self.body_len
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub kind: MessageKind,
    pub flags: u8,
    pub serial: u32,
    pub endian: Endian,
    pub fields: Fields,
    pub body: Vec<u8>,
}

fn set_once<T>(slot: &mut Option<T>, value: T, name: &str) -> Result<(), DbusError> {
    if slot.replace(value).is_some() {
        return Err(DbusError::malformed(format!("the header field {name} appears twice")));
    }
    Ok(())
}

fn wrong_type(code: u8) -> DbusError {
    DbusError::malformed(format!("the header field {code} has the wrong type"))
}

fn checked_name(text: &str, code: u8) -> Result<String, DbusError> {
    if text.is_empty() || text.len() > MAX_NAME_BYTES {
        return Err(DbusError::malformed(format!("the header field {code} has a bad length")));
    }
    Ok(text.to_owned())
}

impl Message {
    pub fn parse(frame: &Frame, bytes: &[u8]) -> Result<Self, DbusError> {
        if bytes.len() != frame.total {
            return Err(DbusError::malformed("the message length does not match its header"));
        }
        let mut decoder = Decoder::at(bytes, 12, frame.endian);
        let cursor = decoder.array(8)?;
        let mut fields = Fields::default();
        let mut reply_serial = None;
        let mut path = None;
        let mut interface = None;
        let mut member = None;
        let mut error_name = None;
        let mut destination = None;
        let mut sender = None;
        let mut signature = None;
        while decoder.has_more(cursor) {
            decoder.align(8)?;
            let code = decoder.u8()?;
            let declared = decoder.signature()?;
            match (code, declared) {
                (FIELD_PATH, "o") => {
                    set_once(&mut path, decoder.object_path()?.to_owned(), "path")?;
                }
                (FIELD_INTERFACE, "s") => {
                    set_once(&mut interface, checked_name(decoder.string()?, code)?, "interface")?;
                }
                (FIELD_MEMBER, "s") => {
                    set_once(&mut member, checked_name(decoder.string()?, code)?, "member")?;
                }
                (FIELD_ERROR_NAME, "s") => {
                    set_once(&mut error_name, checked_name(decoder.string()?, code)?, "error")?;
                }
                (FIELD_REPLY_SERIAL, "u") => {
                    set_once(&mut reply_serial, decoder.u32()?, "reply serial")?;
                }
                (FIELD_DESTINATION, "s") => {
                    set_once(
                        &mut destination,
                        checked_name(decoder.string()?, code)?,
                        "destination",
                    )?;
                }
                (FIELD_SENDER, "s") => {
                    set_once(&mut sender, checked_name(decoder.string()?, code)?, "sender")?;
                }
                (FIELD_SIGNATURE, "g") => {
                    set_once(&mut signature, decoder.signature()?.to_owned(), "signature")?;
                }
                (FIELD_UNIX_FDS, "u") => {
                    if decoder.u32()? != 0 {
                        return Err(DbusError::malformed("file descriptors are not supported"));
                    }
                }
                (FIELD_PATH..=FIELD_UNIX_FDS, _) => return Err(wrong_type(code)),
                (_, other) => {
                    let kind = parse_single(other)?;
                    decoder.value(&kind)?;
                }
            }
        }
        decoder.finish_array(cursor)?;
        decoder.align(8)?;
        if decoder.position() != frame.body_offset() {
            return Err(DbusError::malformed("the header does not end where the body starts"));
        }
        fields.path = path;
        fields.interface = interface;
        fields.member = member;
        fields.error_name = error_name;
        fields.reply_serial = reply_serial;
        fields.destination = destination;
        fields.sender = sender;
        fields.signature = signature.unwrap_or_default();
        if fields.signature.is_empty() && frame.body_len != 0 {
            return Err(DbusError::malformed("a body without a signature"));
        }
        let message = Self {
            kind: frame.kind,
            flags: frame.flags,
            serial: frame.serial,
            endian: frame.endian,
            fields,
            body: bytes[frame.body_offset()..].to_vec(),
        };
        message.require_fields()?;
        Ok(message)
    }

    fn require_fields(&self) -> Result<(), DbusError> {
        let fields = &self.fields;
        let complete = match self.kind {
            MessageKind::MethodCall => fields.path.is_some() && fields.member.is_some(),
            MessageKind::MethodReturn => fields.reply_serial.is_some(),
            MessageKind::Error => fields.error_name.is_some() && fields.reply_serial.is_some(),
            MessageKind::Signal => {
                fields.path.is_some() && fields.interface.is_some() && fields.member.is_some()
            }
        };
        if complete {
            Ok(())
        } else {
            Err(DbusError::malformed("a required header field is missing"))
        }
    }

    pub fn decode(bytes: &[u8], max_total: usize) -> Result<Self, DbusError> {
        let first: &[u8; FIXED_HEADER_BYTES] = bytes
            .get(..FIXED_HEADER_BYTES)
            .and_then(|head| head.try_into().ok())
            .ok_or_else(|| DbusError::malformed("the message is shorter than its header"))?;
        let frame = Frame::parse(first, max_total)?;
        Self::parse(&frame, bytes)
    }

    pub fn error_text(&self) -> String {
        if !self.fields.signature.starts_with('s') {
            return String::new();
        }
        let mut decoder = Decoder::new(&self.body, self.endian);
        let Ok(text) = decoder.string() else { return String::new() };
        text.chars()
            .filter(|character| !character.is_control())
            .take(MAX_ERROR_TEXT_BYTES)
            .collect()
    }

    pub fn into_reply(self) -> Reply {
        Reply { signature: self.fields.signature, endian: self.endian, body: self.body }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub signature: String,
    pub endian: Endian,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn decoder(&self) -> Decoder<'_> {
        Decoder::new(&self.body, self.endian)
    }

    pub fn values(&self) -> Result<Vec<Value>, DbusError> {
        let kinds = parse_signature(&self.signature)?;
        self.decoder().values(&kinds)
    }

    pub fn expect_signature(&self, expected: &str) -> Result<(), DbusError> {
        if self.signature == expected {
            Ok(())
        } else {
            Err(DbusError::UnexpectedReply(format!(
                "expected the signature {expected:?} and received {:?}",
                self.signature
            )))
        }
    }
}

pub fn valid_member(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_NAME_BYTES
        && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        && !text.as_bytes()[0].is_ascii_digit()
}

pub fn valid_dotted_name(text: &str) -> bool {
    text.len() <= MAX_NAME_BYTES
        && text.split('.').count() >= 2
        && text.split('.').all(|element| {
            valid_member(element) || (element.contains('-') && element.bytes().all(is_name_byte))
        })
}

fn is_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

pub fn valid_bus_name(text: &str) -> bool {
    match text.strip_prefix(':') {
        Some(unique) => {
            !unique.is_empty()
                && unique.len() <= MAX_NAME_BYTES
                && unique.split('.').count() >= 2
                && unique
                    .split('.')
                    .all(|element| !element.is_empty() && element.bytes().all(is_name_byte))
        }
        None => valid_dotted_name(text),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub(crate) destination: String,
    pub(crate) path: String,
    pub(crate) interface: String,
    pub(crate) member: String,
    pub(crate) signature: String,
    pub(crate) body: Vec<u8>,
}

fn write_field(
    encoder: &mut Encoder,
    code: u8,
    signature: &str,
    text: &str,
) -> Result<(), DbusError> {
    encoder.align(8);
    encoder.u8(code);
    encoder.signature(signature)?;
    if signature == "g" { encoder.signature(text) } else { encoder.string(text) }
}

fn header_start(kind: MessageKind, body_len: usize, serial: u32) -> Result<Encoder, DbusError> {
    let mut encoder = Encoder::new();
    encoder.raw(&[b'l', kind.code(), 0, PROTOCOL_VERSION]);
    encoder.u32(u32::try_from(body_len).map_err(|_| DbusError::LimitExceeded("body length"))?);
    encoder.u32(serial);
    Ok(encoder)
}

impl Call {
    pub(crate) fn unchecked(
        destination: &str,
        path: &str,
        interface: &str,
        member: &str,
        signature: &str,
        body: Vec<u8>,
    ) -> Self {
        Self {
            destination: destination.to_owned(),
            path: path.to_owned(),
            interface: interface.to_owned(),
            member: member.to_owned(),
            signature: signature.to_owned(),
            body,
        }
    }

    pub fn encode(&self, serial: u32) -> Result<Vec<u8>, DbusError> {
        let mut encoder = header_start(MessageKind::MethodCall, self.body.len(), serial)?;
        let fields = encoder.begin_array(8);
        write_field(&mut encoder, FIELD_PATH, "o", &self.path)?;
        write_field(&mut encoder, FIELD_DESTINATION, "s", &self.destination)?;
        write_field(&mut encoder, FIELD_INTERFACE, "s", &self.interface)?;
        write_field(&mut encoder, FIELD_MEMBER, "s", &self.member)?;
        if !self.signature.is_empty() {
            write_field(&mut encoder, FIELD_SIGNATURE, "g", &self.signature)?;
        }
        encoder.end_array(fields)?;
        encoder.align(8);
        encoder.raw(&self.body);
        Ok(encoder.into_bytes())
    }
}

#[cfg(any(test, feature = "fake"))]
pub fn encode_reply(
    serial: u32,
    reply_serial: u32,
    signature: &str,
    body: &[u8],
) -> Result<Vec<u8>, DbusError> {
    let mut encoder = header_start(MessageKind::MethodReturn, body.len(), serial)?;
    let fields = encoder.begin_array(8);
    encoder.align(8);
    encoder.u8(FIELD_REPLY_SERIAL);
    encoder.signature("u")?;
    encoder.u32(reply_serial);
    if !signature.is_empty() {
        write_field(&mut encoder, FIELD_SIGNATURE, "g", signature)?;
    }
    encoder.end_array(fields)?;
    encoder.align(8);
    encoder.raw(body);
    Ok(encoder.into_bytes())
}

#[cfg(any(test, feature = "fake"))]
pub fn encode_error(
    serial: u32,
    reply_serial: u32,
    name: &str,
    text: &str,
) -> Result<Vec<u8>, DbusError> {
    let mut body = Encoder::new();
    body.string(text)?;
    let body = body.into_bytes();
    let mut encoder = header_start(MessageKind::Error, body.len(), serial)?;
    let fields = encoder.begin_array(8);
    write_field(&mut encoder, FIELD_ERROR_NAME, "s", name)?;
    encoder.align(8);
    encoder.u8(FIELD_REPLY_SERIAL);
    encoder.signature("u")?;
    encoder.u32(reply_serial);
    write_field(&mut encoder, FIELD_SIGNATURE, "g", "s")?;
    encoder.end_array(fields)?;
    encoder.align(8);
    encoder.raw(&body);
    Ok(encoder.into_bytes())
}

#[cfg(any(test, feature = "fake"))]
pub fn encode_signal(
    serial: u32,
    path: &str,
    interface: &str,
    member: &str,
    signature: &str,
    body: &[u8],
) -> Result<Vec<u8>, DbusError> {
    let mut encoder = header_start(MessageKind::Signal, body.len(), serial)?;
    let fields = encoder.begin_array(8);
    write_field(&mut encoder, FIELD_PATH, "o", path)?;
    write_field(&mut encoder, FIELD_INTERFACE, "s", interface)?;
    write_field(&mut encoder, FIELD_MEMBER, "s", member)?;
    if !signature.is_empty() {
        write_field(&mut encoder, FIELD_SIGNATURE, "g", signature)?;
    }
    encoder.end_array(fields)?;
    encoder.align(8);
    encoder.raw(body);
    Ok(encoder.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::{
        Call, FIXED_HEADER_BYTES, Frame, MAX_FIELDS_BYTES, Message, MessageKind, encode_error,
        encode_reply, encode_signal, valid_bus_name, valid_dotted_name, valid_member,
    };
    use crate::decode::Endian;
    use crate::error::DbusError;

    const HELLO: [u8; 128] = [
        0x6c, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x6e, 0x00, 0x00,
        0x00, 0x01, 0x01, 0x6f, 0x00, 0x15, 0x00, 0x00, 0x00, b'/', b'o', b'r', b'g', b'/', b'f',
        b'r', b'e', b'e', b'd', b'e', b's', b'k', b't', b'o', b'p', b'/', b'D', b'B', b'u', b's',
        0x00, 0x00, 0x00, 0x06, 0x01, 0x73, 0x00, 0x14, 0x00, 0x00, 0x00, b'o', b'r', b'g', b'.',
        b'f', b'r', b'e', b'e', b'd', b'e', b's', b'k', b't', b'o', b'p', b'.', b'D', b'B', b'u',
        b's', 0x00, 0x00, 0x00, 0x00, 0x02, 0x01, 0x73, 0x00, 0x14, 0x00, 0x00, 0x00, b'o', b'r',
        b'g', b'.', b'f', b'r', b'e', b'e', b'd', b'e', b's', b'k', b't', b'o', b'p', b'.', b'D',
        b'B', b'u', b's', 0x00, 0x00, 0x00, 0x00, 0x03, 0x01, 0x73, 0x00, 0x05, 0x00, 0x00, 0x00,
        b'H', b'e', b'l', b'l', b'o', 0x00, 0x00, 0x00,
    ];

    fn hello() -> Call {
        Call::unchecked(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "Hello",
            "",
            Vec::new(),
        )
    }

    #[test]
    fn the_hello_call_matches_the_bytes_of_the_specification_example() {
        assert_eq!(hello().encode(1).unwrap(), HELLO);
    }

    #[test]
    fn the_hello_call_decodes_back_to_its_fields() {
        let message = Message::decode(&HELLO, 4096).unwrap();
        assert_eq!(message.kind, MessageKind::MethodCall);
        assert_eq!(message.serial, 1);
        assert_eq!(message.fields.path.as_deref(), Some("/org/freedesktop/DBus"));
        assert_eq!(message.fields.destination.as_deref(), Some("org.freedesktop.DBus"));
        assert_eq!(message.fields.interface.as_deref(), Some("org.freedesktop.DBus"));
        assert_eq!(message.fields.member.as_deref(), Some("Hello"));
        assert_eq!(message.fields.signature, "");
        assert_eq!(message.body, Vec::<u8>::new());
    }

    #[test]
    fn a_reply_carries_its_serial_signature_and_body() {
        let bytes = encode_reply(5, 1, "s", &[3, 0, 0, 0, b':', b'1', b'7', 0]).unwrap();
        let message = Message::decode(&bytes, 4096).unwrap();
        assert_eq!(message.kind, MessageKind::MethodReturn);
        assert_eq!(message.fields.reply_serial, Some(1));
        let reply = message.into_reply();
        assert_eq!(reply.values().unwrap()[0].as_str(), Some(":17"));
        assert!(reply.expect_signature("s").is_ok());
        assert!(matches!(reply.expect_signature("u"), Err(DbusError::UnexpectedReply(_))));
    }

    #[test]
    fn an_error_carries_its_name_and_a_sanitized_text() {
        let bytes = encode_error(7, 2, "org.freedesktop.DBus.Error.AccessDenied", "no\x1b[31m way")
            .unwrap();
        let message = Message::decode(&bytes, 4096).unwrap();
        assert_eq!(message.kind, MessageKind::Error);
        assert_eq!(
            message.fields.error_name.as_deref(),
            Some("org.freedesktop.DBus.Error.AccessDenied")
        );
        assert_eq!(message.error_text(), "no[31m way");
    }

    #[test]
    fn a_signal_needs_a_path_an_interface_and_a_member() {
        let bytes = encode_signal(9, "/org/x", "org.x.I", "Changed", "", &[]).unwrap();
        let message = Message::decode(&bytes, 4096).unwrap();
        assert_eq!(message.kind, MessageKind::Signal);
        let mut broken = bytes.clone();
        broken[1] = 2;
        assert!(Message::decode(&broken, 4096).is_err());
    }

    #[test]
    fn big_endian_messages_are_read() {
        let mut bytes = vec![b'B', 2, 0, 1, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 8];
        bytes.extend_from_slice(&[5, 1, b'u', 0, 0, 0, 0, 2]);
        let message = Message::decode(&bytes, 4096).unwrap();
        assert_eq!(message.endian, Endian::Big);
        assert_eq!(message.fields.reply_serial, Some(2));
    }

    #[test]
    fn the_frame_refuses_a_message_larger_than_the_limit_before_reading_it() {
        let mut first = [0_u8; FIXED_HEADER_BYTES];
        first[..4].copy_from_slice(&[b'l', 2, 0, 1]);
        first[4..8].copy_from_slice(&(10_000_u32).to_le_bytes());
        first[8..12].copy_from_slice(&1_u32.to_le_bytes());
        first[12..16].copy_from_slice(&8_u32.to_le_bytes());
        assert!(matches!(
            Frame::parse(&first, 4096),
            Err(DbusError::MessageTooLarge { size: 10_024, limit: 4096 })
        ));
        assert!(Frame::parse(&first, 20_000).is_ok());
        first[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(Frame::parse(&first, 1 << 20), Err(DbusError::MessageTooLarge { .. })));
    }

    #[test]
    fn the_frame_refuses_a_bad_marker_type_version_serial_and_field_length() {
        let good = {
            let mut first = [0_u8; FIXED_HEADER_BYTES];
            first[..4].copy_from_slice(&[b'l', 2, 0, 1]);
            first[8..12].copy_from_slice(&1_u32.to_le_bytes());
            first
        };
        assert!(Frame::parse(&good, 4096).is_ok());
        for (index, value) in [(0, b'x'), (1, 9), (1, 0), (3, 2)] {
            let mut first = good;
            first[index] = value;
            assert!(Frame::parse(&first, 4096).is_err(), "byte {index} = {value}");
        }
        let mut zero_serial = good;
        zero_serial[8..12].copy_from_slice(&0_u32.to_le_bytes());
        assert!(Frame::parse(&zero_serial, 4096).is_err());
        let mut long_fields = good;
        let long = u32::try_from(MAX_FIELDS_BYTES + 1).unwrap();
        long_fields[12..16].copy_from_slice(&long.to_le_bytes());
        assert!(matches!(Frame::parse(&long_fields, 1 << 20), Err(DbusError::LimitExceeded(_))));
    }

    #[test]
    fn a_reply_without_its_serial_or_with_a_duplicate_field_is_refused() {
        let bare = vec![b'l', 2, 0, 1, 0, 0, 0, 0, 5, 0, 0, 0, 0, 0, 0, 0];
        assert!(Message::decode(&bare, 4096).is_err());
        let mut twice = vec![b'l', 2, 0, 1, 0, 0, 0, 0, 5, 0, 0, 0, 16, 0, 0, 0];
        twice.extend_from_slice(&[5, 1, b'u', 0, 1, 0, 0, 0, 5, 1, b'u', 0, 2, 0, 0, 0]);
        assert!(matches!(Message::decode(&twice, 4096), Err(DbusError::Malformed(_))));
        let once =
            vec![b'l', 2, 0, 1, 0, 0, 0, 0, 5, 0, 0, 0, 8, 0, 0, 0, 5, 1, b'u', 0, 1, 0, 0, 0];
        assert!(Message::decode(&once, 4096).is_ok());
    }

    #[test]
    fn no_prefix_of_a_valid_message_decodes_and_none_panics() {
        let bytes = encode_reply(5, 1, "s", &[3, 0, 0, 0, b':', b'1', b'7', 0]).unwrap();
        for cut in 0..bytes.len() {
            assert!(Message::decode(&bytes[..cut], 4096).is_err(), "cut at {cut}");
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(Message::decode(&longer, 4096).is_err());
    }

    #[test]
    fn flipping_any_single_byte_never_panics() {
        let bytes = encode_reply(5, 1, "s", &[3, 0, 0, 0, b':', b'1', b'7', 0]).unwrap();
        for index in 0..bytes.len() {
            for flip in [0x01_u8, 0x80, 0xff] {
                let mut mutated = bytes.clone();
                mutated[index] ^= flip;
                let _ = Message::decode(&mutated, 4096);
            }
        }
    }

    #[test]
    fn a_body_without_a_signature_is_refused() {
        let mut bytes = encode_reply(5, 1, "", &[]).unwrap();
        bytes[4] = 4;
        bytes.extend_from_slice(&[1, 2, 3, 4]);
        assert!(Message::decode(&bytes, 4096).is_err());
    }

    #[test]
    fn names_are_validated() {
        assert!(valid_member("ListUnits"));
        assert!(valid_member("_x1"));
        assert!(!valid_member("1x"));
        assert!(!valid_member("a.b"));
        assert!(!valid_member(""));
        assert!(valid_dotted_name("org.freedesktop.systemd1.Manager"));
        assert!(valid_dotted_name("org.freedesktop.systemd1"));
        assert!(!valid_dotted_name("nodots"));
        assert!(!valid_dotted_name("a..b"));
        assert!(valid_bus_name(":1.42"));
        assert!(valid_bus_name("org.freedesktop.DBus"));
        assert!(!valid_bus_name(":"));
        assert!(!valid_bus_name(":1"));
        assert!(!valid_bus_name("bad name.x"));
    }
}
