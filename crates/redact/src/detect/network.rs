use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::str::FromStr;

use crate::Kind;
use crate::charset::{Charset, is_alphanumeric};
use crate::spans::Spans;

const MAX_LOCAL: usize = 64;
const MAX_DOMAIN: usize = 253;
const MAX_ADDRESS: usize = 45;

const LOCAL: Charset = Charset::new(&[
    (b'0', b'9'),
    (b'A', b'Z'),
    (b'a', b'z'),
    (b'.', b'.'),
    (b'_', b'_'),
    (b'%', b'%'),
    (b'+', b'+'),
    (b'-', b'-'),
]);

const DOMAIN: Charset =
    Charset::new(&[(b'0', b'9'), (b'A', b'Z'), (b'a', b'z'), (b'.', b'.'), (b'-', b'-')]);

const ADDRESS: Charset =
    Charset::new(&[(b'0', b'9'), (b'a', b'f'), (b'A', b'F'), (b':', b':'), (b'.', b'.')]);

pub(crate) fn emails(text: &str, claimed: &[usize], spans: &mut Spans) {
    debug_assert!(claimed.windows(2).all(|pair| pair[0] < pair[1]));
    let bytes = text.as_bytes();
    let mut index = 0;
    while let Some(offset) =
        bytes.get(index..).and_then(|rest| rest.iter().position(|byte| *byte == b'@'))
    {
        let at = index + offset;
        index = at + 1;
        if claimed.binary_search(&at).is_ok() {
            continue;
        }
        let local_start = local_start(bytes, at);
        let Some(domain_end) = domain_end(bytes, at + 1) else {
            continue;
        };
        if local_start < at {
            spans.push(text, local_start, domain_end, Kind::Email);
            index = domain_end;
        }
    }
}

fn local_start(bytes: &[u8], at: usize) -> usize {
    let mut start = at;
    while start > 0 && at - start < MAX_LOCAL && LOCAL.contains(bytes[start - 1]) {
        start -= 1;
    }
    while start < at && matches!(bytes[start], b'.' | b'-') {
        start += 1;
    }
    start
}

fn domain_end(bytes: &[u8], from: usize) -> Option<usize> {
    let rest = bytes.get(from..)?;
    let mut length =
        rest.iter().take(MAX_DOMAIN).take_while(|byte| DOMAIN.contains(**byte)).count();
    while length > 0 && matches!(rest[length - 1], b'.' | b'-') {
        length -= 1;
    }
    let domain = rest.get(..length)?;
    let labels: Vec<&[u8]> = domain.split(|byte| *byte == b'.').collect();
    let valid = labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty() && label.first() != Some(&b'-') && label.last() != Some(&b'-')
        })
        && labels
            .last()
            .is_some_and(|tld| tld.len() >= 2 && tld.iter().all(u8::is_ascii_alphabetic));
    valid.then_some(from + length)
}

pub(crate) fn addresses(text: &str, spans: &mut Spans) {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if !ADDRESS.contains(bytes[index]) {
            index += 1;
            continue;
        }
        let start = index;
        while index < bytes.len() && ADDRESS.contains(bytes[index]) {
            index += 1;
        }
        let end = index;
        if !bounded(bytes, start, end) {
            continue;
        }
        if let Some(found) = address_in(bytes.get(start..end).unwrap_or_default()) {
            spans.push(text, start, start + found, Kind::IpAddress);
        }
    }
}

fn bounded(bytes: &[u8], start: usize, end: usize) -> bool {
    let before = start == 0
        || bytes.get(start - 1).is_none_or(|byte| !is_alphanumeric(*byte) && *byte != b'_');
    let after = bytes.get(end).is_none_or(|byte| !is_alphanumeric(*byte) && *byte != b'_');
    before && after
}

fn address_in(run: &[u8]) -> Option<usize> {
    let mut trimmed = run;
    while let Some((last, rest)) = trimmed.split_last() {
        if matches!(last, b'.' | b':') && rest.iter().any(|byte| *byte != b'.' && *byte != b':') {
            trimmed = rest;
        } else {
            break;
        }
    }
    if trimmed.len() > MAX_ADDRESS || trimmed.len() < 7 {
        return None;
    }
    let text = std::str::from_utf8(trimmed).ok()?;
    let colons = text.matches(':').count();
    let dots = text.matches('.').count();
    if colons == 0 && dots == 3 {
        return public(Ipv4Addr::from_str(text).ok()?.into()).then_some(trimmed.len());
    }
    if colons == 1 && dots == 3 {
        let (host, port) = text.split_once(':')?;
        if !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()) {
            return public(Ipv4Addr::from_str(host).ok()?.into()).then_some(host.len());
        }
        return None;
    }
    if colons >= 2 && trimmed.iter().any(u8::is_ascii_digit) {
        return public(Ipv6Addr::from_str(text).ok()?.into()).then_some(trimmed.len());
    }
    None
}

fn public(address: IpAddr) -> bool {
    !(address.is_loopback() || address.is_unspecified())
}

#[cfg(test)]
mod tests {
    use super::{addresses, emails};
    use crate::spans::Spans;

    fn masked_addresses(text: &str) -> Vec<String> {
        let mut spans = Spans::default();
        addresses(text, &mut spans);
        spans.merged().into_iter().map(|span| text[span.start..span.end].to_owned()).collect()
    }

    fn masked_emails(text: &str) -> Vec<String> {
        let mut spans = Spans::default();
        emails(text, &[], &mut spans);
        spans.merged().into_iter().map(|span| text[span.start..span.end].to_owned()).collect()
    }

    #[test]
    fn ipv4_addresses_are_found_with_or_without_a_port() {
        assert_eq!(
            masked_addresses("from 192.0.2.10 to 198.51.100.7:443 ok"),
            ["192.0.2.10", "198.51.100.7"]
        );
        assert_eq!(masked_addresses("addr=203.0.113.9."), ["203.0.113.9"]);
    }

    #[test]
    fn ipv6_addresses_are_found() {
        assert_eq!(masked_addresses("peer 2001:db8::1 up"), ["2001:db8::1"]);
        assert_eq!(
            masked_addresses("peer [2001:db8:85a3::8a2e:370:7334]:443"),
            ["2001:db8:85a3::8a2e:370:7334"]
        );
        assert_eq!(masked_addresses("mapped ::ffff:192.0.2.1 x"), ["::ffff:192.0.2.1"]);
    }

    #[test]
    fn loopback_and_unspecified_addresses_are_kept() {
        assert_eq!(masked_addresses("bind 127.0.0.1:8080 0.0.0.0 ::1 ::").len(), 0);
    }

    #[test]
    fn versions_times_and_hardware_addresses_are_not_addresses() {
        for text in [
            "version 1.2.3",
            "v1.2.3.4",
            "build 1.2.3.4.5",
            "at 12:34:56.789",
            "mac aa:bb:cc:dd:ee:ff",
            "256.1.1.1",
            "010.1.1.1",
            "ratio 3.14159",
            "std::string",
            "abc::def",
        ] {
            assert!(masked_addresses(text).is_empty(), "{text}");
        }
    }

    #[test]
    fn emails_are_found() {
        assert_eq!(
            masked_emails("mail alice.smith+tag@example.com now"),
            ["alice.smith+tag@example.com"]
        );
        assert_eq!(masked_emails("<bob@mail.example.co.uk>"), ["bob@mail.example.co.uk"]);
    }

    #[test]
    fn things_that_only_look_like_emails_are_not_masked() {
        for text in ["root@localhost", "@handle", "a@b", "x@y.z", "user@-bad.com", "@@@@"] {
            assert!(masked_emails(text).is_empty(), "{text}");
        }
    }

    #[test]
    fn an_at_sign_claimed_by_a_url_is_skipped() {
        let text = "ssh://user:pw@host.example.com/x";
        let mut spans = Spans::default();
        let at = text.find('@').unwrap_or(0);
        emails(text, &[at], &mut spans);
        assert_eq!(spans.merged().len(), 0);
    }

    #[test]
    fn long_inputs_stay_linear() {
        let started = std::time::Instant::now();
        assert_eq!(masked_emails(&"a@a".repeat(300_000)).len(), 0);
        assert_eq!(
            masked_emails(&format!("{}@{}", "a".repeat(1 << 19), "b".repeat(1 << 19))).len(),
            0
        );
        assert_eq!(masked_addresses(&"1.2.3.".repeat(150_000)).len(), 0);
        assert_eq!(masked_addresses(&"a:".repeat(1 << 19)).len(), 0);
        assert!(started.elapsed().as_secs() < 5);
    }
}
