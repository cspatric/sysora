use crate::error::DbusError;

pub const MAX_AUTH_LINE_BYTES: usize = 1024;
pub const BEGIN: &[u8] = b"BEGIN\r\n";
const MAX_GUID_BYTES: usize = 64;
const MAX_ECHO_BYTES: usize = 80;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Accepted,
    Rejected(String),
}

fn printable(text: &str) -> String {
    text.chars()
        .map(
            |character| {
                if character.is_ascii_graphic() || character == ' ' { character } else { '?' }
            },
        )
        .take(MAX_ECHO_BYTES)
        .collect()
}

pub fn hex(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    for byte in text.bytes() {
        out.push(char::from_digit(u32::from(byte >> 4), 16).unwrap_or('0'));
        out.push(char::from_digit(u32::from(byte & 0x0f), 16).unwrap_or('0'));
    }
    out
}

pub fn external_request(uid: u32) -> Vec<u8> {
    let mut request = vec![0_u8];
    request.extend_from_slice(b"AUTH EXTERNAL ");
    request.extend_from_slice(hex(&uid.to_string()).as_bytes());
    request.extend_from_slice(b"\r\n");
    request
}

pub fn parse_answer(line: &str) -> Result<Answer, DbusError> {
    let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
    match word {
        "OK" => {
            let guid = rest.trim();
            if guid.is_empty()
                || guid.len() > MAX_GUID_BYTES
                || !guid.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                return Err(DbusError::AuthProtocol(
                    "the server identifier is not hexadecimal".into(),
                ));
            }
            Ok(Answer::Accepted)
        }
        "REJECTED" => Ok(Answer::Rejected(printable(rest))),
        "ERROR" | "DATA" | "AGREE_UNIX_FD" => {
            Ok(Answer::Rejected(format!("{word} {}", printable(rest)).trim().to_owned()))
        }
        other => {
            Err(DbusError::AuthProtocol(format!("the reply starts with {:?}", printable(other))))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Answer, external_request, hex, parse_answer};
    use crate::error::DbusError;

    #[test]
    fn the_external_request_carries_the_user_id_as_hexadecimal_text() {
        assert_eq!(hex("1000"), "31303030");
        assert_eq!(external_request(1000), b"\0AUTH EXTERNAL 31303030\r\n");
        assert_eq!(external_request(0), b"\0AUTH EXTERNAL 30\r\n");
    }

    #[test]
    fn an_ok_with_a_hexadecimal_identifier_is_accepted() {
        assert_eq!(parse_answer("OK 0123456789abcdef0123456789abcdef").unwrap(), Answer::Accepted);
    }

    #[test]
    fn a_rejection_or_error_is_not_an_acceptance_and_is_echoed_safely() {
        assert_eq!(
            parse_answer("REJECTED EXTERNAL").unwrap(),
            Answer::Rejected("EXTERNAL".to_owned())
        );
        let Answer::Rejected(text) = parse_answer("ERROR bad \x1b[0m thing").unwrap() else {
            panic!("accepted");
        };
        assert!(text.starts_with("ERROR bad"));
        assert!(!text.contains('\x1b'));
    }

    #[test]
    fn anything_else_is_a_protocol_error() {
        for line in ["", "HELLO", "OK", "OK not hex!", "OK ", "ok 00"] {
            assert!(matches!(parse_answer(line), Err(DbusError::AuthProtocol(_))), "{line:?}");
        }
        let long = format!("OK {}", "a".repeat(200));
        assert!(parse_answer(&long).is_err());
    }
}
