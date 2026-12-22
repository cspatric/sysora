use std::fmt::Write as _;

use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use sysora_provider::{ErrorKind, ProviderError};
use zeroize::Zeroizing;

pub const ALGORITHM: &str = "AWS4-HMAC-SHA256";
const TERMINATOR: &str = "aws4_request";

type HmacSha256 = Hmac<Sha256>;

#[derive(Clone, Copy, Debug)]
pub struct Input<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub query: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub payload: &'a [u8],
    pub region: &'a str,
    pub service: &'a str,
    pub access_key_id: &'a str,
    pub secret_access_key: &'a [u8],
    pub unix_seconds: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signed {
    pub amz_date: String,
    pub authorization: String,
    pub signature: String,
}

pub fn sign(input: &Input<'_>) -> Result<Signed, ProviderError> {
    let (date, amz_date) = timestamps(input.unix_seconds);
    let (canonical, signed_headers) = canonical_request(input, &amz_date);
    let scope = format!("{date}/{}/{}/{TERMINATOR}", input.region, input.service);
    let to_sign = string_to_sign(&amz_date, &scope, &canonical);
    let key = signing_key(input.secret_access_key, &date, input.region, input.service)?;
    let signature = hex(&mac(&key, to_sign.as_bytes())?);
    let authorization = format!(
        "{ALGORITHM} Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}",
        input.access_key_id
    );
    Ok(Signed { amz_date, authorization, signature })
}

fn canonical_request(input: &Input<'_>, amz_date: &str) -> (String, String) {
    let mut headers: Vec<(String, String)> = input
        .headers
        .iter()
        .filter(|(name, _)| !name.eq_ignore_ascii_case("x-amz-date"))
        .map(|(name, value)| (name.to_ascii_lowercase(), collapse(value)))
        .collect();
    headers.push(("x-amz-date".to_owned(), amz_date.to_owned()));
    headers.sort();
    let mut block = String::new();
    for (name, value) in &headers {
        let _ = writeln!(block, "{name}:{value}");
    }
    let signed_headers =
        headers.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>().join(";");
    let payload_hash = hex(&Sha256::digest(input.payload));
    let canonical = format!(
        "{}\n{}\n{}\n{block}\n{signed_headers}\n{payload_hash}",
        input.method,
        canonical_path(input.path),
        input.query
    );
    (canonical, signed_headers)
}

fn collapse(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn canonical_path(path: &str) -> String {
    let mut encoded = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/') {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

fn string_to_sign(amz_date: &str, scope: &str, canonical: &str) -> String {
    format!("{ALGORITHM}\n{amz_date}\n{scope}\n{}", hex(&Sha256::digest(canonical.as_bytes())))
}

fn mac(key: &[u8], data: &[u8]) -> Result<Zeroizing<Vec<u8>>, ProviderError> {
    let mut mac = HmacSha256::new_from_slice(key).map_err(|_| {
        ProviderError::new(ErrorKind::Credential, "the secret access key cannot be used to sign")
    })?;
    mac.update(data);
    Ok(Zeroizing::new(mac.finalize().into_bytes().to_vec()))
}

fn signing_key(
    secret: &[u8],
    date: &str,
    region: &str,
    service: &str,
) -> Result<Zeroizing<Vec<u8>>, ProviderError> {
    let mut seed = Zeroizing::new(b"AWS4".to_vec());
    seed.extend_from_slice(secret);
    let date_key = mac(&seed, date.as_bytes())?;
    let region_key = mac(&date_key, region.as_bytes())?;
    let service_key = mac(&region_key, service.as_bytes())?;
    mac(&service_key, TERMINATOR.as_bytes())
}

pub fn timestamps(unix_seconds: u64) -> (String, String) {
    let days = unix_seconds / 86_400;
    let rest = unix_seconds % 86_400;
    let (year, month, day) = civil(days);
    let (hour, minute, second) = (rest / 3600, rest % 3600 / 60, rest % 60);
    (
        format!("{year:04}{month:02}{day:02}"),
        format!("{year:04}{month:02}{day:02}T{hour:02}{minute:02}{second:02}Z"),
    )
}

fn civil(days: u64) -> (u64, u64, u64) {
    let shifted = days + 719_468;
    let era = shifted / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::{
        Input, canonical_path, canonical_request, hex, sign, signing_key, string_to_sign,
        timestamps,
    };
    use sha2::{Digest, Sha256};

    const SECRET: &[u8] = b"wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY";

    fn iam_headers() -> [(&'static str, &'static str); 2] {
        [
            ("Content-Type", "application/x-www-form-urlencoded; charset=utf-8"),
            ("Host", "iam.amazonaws.com"),
        ]
    }

    fn iam_input<'a>(headers: &'a [(&'a str, &'a str)]) -> Input<'a> {
        Input {
            method: "GET",
            path: "/",
            query: "Action=ListUsers&Version=2010-05-08",
            headers,
            payload: b"",
            region: "us-east-1",
            service: "iam",
            access_key_id: "AKIDEXAMPLE",
            secret_access_key: SECRET,
            unix_seconds: 1_440_938_160,
        }
    }

    #[test]
    fn the_aws_documentation_example_for_list_users_is_reproduced_step_by_step() {
        let headers = iam_headers();
        let input = iam_input(&headers);
        let (canonical, signed_headers) = canonical_request(&input, "20150830T123600Z");
        assert_eq!(
            canonical,
            "GET\n/\nAction=ListUsers&Version=2010-05-08\n\
             content-type:application/x-www-form-urlencoded; charset=utf-8\n\
             host:iam.amazonaws.com\n\
             x-amz-date:20150830T123600Z\n\n\
             content-type;host;x-amz-date\n\
             e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(signed_headers, "content-type;host;x-amz-date");
        assert_eq!(
            hex(&Sha256::digest(canonical.as_bytes())),
            "f536975d06c0309214f805bb90ccff089219ecd68b2577efef23edd43b7e1a59"
        );
        let to_sign =
            string_to_sign("20150830T123600Z", "20150830/us-east-1/iam/aws4_request", &canonical);
        assert_eq!(
            to_sign,
            "AWS4-HMAC-SHA256\n20150830T123600Z\n20150830/us-east-1/iam/aws4_request\n\
             f536975d06c0309214f805bb90ccff089219ecd68b2577efef23edd43b7e1a59"
        );
        let key = signing_key(SECRET, "20150830", "us-east-1", "iam").unwrap();
        assert_eq!(hex(&key), "c4afb1cc5771d871763a393e44b703571b55cc28424d1a5e86da6ed3c154a4b9");
        let signed = sign(&input).unwrap();
        assert_eq!(
            signed.signature,
            "5d672d79c15b13162d9279b0855cfba6789a8edb4c82c400e06b5924a6f2b5d7"
        );
        assert_eq!(
            signed.authorization,
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/iam/aws4_request, \
             SignedHeaders=content-type;host;x-amz-date, \
             Signature=5d672d79c15b13162d9279b0855cfba6789a8edb4c82c400e06b5924a6f2b5d7"
        );
        assert_eq!(signed.amz_date, "20150830T123600Z");
    }

    #[test]
    fn the_get_vanilla_case_of_the_aws_test_suite_is_reproduced() {
        let headers = [("Host", "example.amazonaws.com")];
        let input = Input {
            method: "GET",
            path: "/",
            query: "",
            headers: &headers,
            payload: b"",
            region: "us-east-1",
            service: "service",
            access_key_id: "AKIDEXAMPLE",
            secret_access_key: SECRET,
            unix_seconds: 1_440_938_160,
        };
        let signed = sign(&input).unwrap();
        assert_eq!(
            signed.signature,
            "5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31"
        );
        assert_eq!(
            signed.authorization,
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, \
             SignedHeaders=host;x-amz-date, \
             Signature=5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31"
        );
    }

    #[test]
    fn the_signature_depends_on_every_input() {
        let headers = iam_headers();
        let base = sign(&iam_input(&headers)).unwrap().signature;
        let mut changed = iam_input(&headers);
        changed.payload = b"x";
        assert_ne!(sign(&changed).unwrap().signature, base);
        let mut changed = iam_input(&headers);
        changed.region = "eu-west-1";
        assert_ne!(sign(&changed).unwrap().signature, base);
        let mut changed = iam_input(&headers);
        changed.unix_seconds += 1;
        assert_ne!(sign(&changed).unwrap().signature, base);
        let mut changed = iam_input(&headers);
        changed.secret_access_key = b"another";
        assert_ne!(sign(&changed).unwrap().signature, base);
        let mut changed = iam_input(&headers);
        changed.path = "/other";
        assert_ne!(sign(&changed).unwrap().signature, base);
        let other = [("Content-Type", "text/plain"), ("Host", "iam.amazonaws.com")];
        assert_ne!(sign(&iam_input(&other)).unwrap().signature, base);
    }

    #[test]
    fn the_order_and_case_of_the_headers_never_change_the_signature_and_the_payload_always_does() {
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let names = ["content-type", "host", "x-amz-security-token", "x-amz-target"];
        let values = ["application/json", "example.com", "token", "target"];
        let mut seen = std::collections::HashSet::new();
        for round in 0..64 {
            let mut order: Vec<usize> = (0..names.len()).collect();
            for index in (1..order.len()).rev() {
                let swap = usize::try_from(next() % (index as u64 + 1)).unwrap();
                order.swap(index, swap);
            }
            let upper = next() % 2 == 0;
            let owned: Vec<(String, &str)> = order
                .iter()
                .map(|&index| {
                    let name = if upper {
                        names[index].to_ascii_uppercase()
                    } else {
                        names[index].to_owned()
                    };
                    (name, values[index])
                })
                .collect();
            let headers: Vec<(&str, &str)> =
                owned.iter().map(|(name, value)| (name.as_str(), *value)).collect();
            let payload = next().to_le_bytes();
            let mut input = iam_input(&headers);
            input.payload = &payload;
            let signature = sign(&input).unwrap().signature;
            let reference_headers: Vec<(&str, &str)> =
                names.iter().copied().zip(values.iter().copied()).collect();
            let mut reference = iam_input(&reference_headers);
            reference.payload = &payload;
            assert_eq!(sign(&reference).unwrap().signature, signature, "round {round}");
            seen.insert((payload, signature));
        }
        let distinct: std::collections::HashSet<_> =
            seen.iter().map(|(_, signature)| signature.clone()).collect();
        assert_eq!(distinct.len(), seen.len());
    }

    #[test]
    fn header_names_are_lowercased_sorted_and_their_spaces_collapsed() {
        let headers =
            [("X-Amz-Security-Token", "  tok   en "), ("Host", "h"), ("Content-Type", "a/b")];
        let input = Input {
            method: "POST",
            path: "/",
            query: "",
            headers: &headers,
            payload: b"",
            region: "r",
            service: "s",
            access_key_id: "K",
            secret_access_key: b"s",
            unix_seconds: 0,
        };
        let (canonical, signed_headers) = canonical_request(&input, "19700101T000000Z");
        assert_eq!(signed_headers, "content-type;host;x-amz-date;x-amz-security-token");
        assert!(canonical.contains("x-amz-security-token:tok en\n"), "{canonical}");
        assert!(canonical.contains("x-amz-date:19700101T000000Z\nx-amz-security-token"));
    }

    #[test]
    fn a_path_that_is_already_encoded_is_encoded_a_second_time() {
        assert_eq!(
            canonical_path("/model/anthropic.claude-3-sonnet-20240229-v1%3A0/converse"),
            "/model/anthropic.claude-3-sonnet-20240229-v1%253A0/converse"
        );
        assert_eq!(canonical_path("/a b/~c_d-e.f"), "/a%20b/~c_d-e.f");
    }

    #[test]
    fn unix_seconds_become_the_two_timestamp_forms() {
        assert_eq!(timestamps(0), ("19700101".to_owned(), "19700101T000000Z".to_owned()));
        assert_eq!(timestamps(1_440_938_160).1, "20150830T123600Z");
        assert_eq!(timestamps(951_782_400).0, "20000229");
        assert_eq!(timestamps(1_700_000_000).1, "20231114T221320Z");
        assert_eq!(timestamps(4_102_444_800).0, "21000101");
        assert_eq!(timestamps(951_782_399).0, "20000228");
        assert_eq!(timestamps(1_709_251_199).1, "20240229T235959Z");
        assert_eq!(timestamps(1_709_251_200).1, "20240301T000000Z");
    }
}
