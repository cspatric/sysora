use super::identity::Identity;

const DOCUMENTATION_ADDRESS: &str = "192.0.2.1";
const DOCUMENTATION_MAC: &str = "00:00:5e:00:53:00";

fn is_address_character(character: char) -> bool {
    character.is_ascii_digit() || character == '.'
}

fn dotted_quads(text: &str) -> Vec<(usize, usize, String)> {
    let mut found = Vec::new();
    let characters: Vec<(usize, char)> = text.char_indices().collect();
    let mut index = 0;
    while index < characters.len() {
        if characters[index].1.is_ascii_digit() {
            let start = index;
            while index < characters.len() && is_address_character(characters[index].1) {
                index += 1;
            }
            let begin = characters[start].0;
            let end = characters.get(index).map_or(text.len(), |item| item.0);
            let candidate = &text[begin..end];
            let parts: Vec<&str> = candidate.split('.').collect();
            let numeric = parts.len() == 4
                && parts.iter().all(|part| {
                    !part.is_empty()
                        && part.len() <= 3
                        && part.parse::<u16>().is_ok_and(|value| value <= 255)
                });
            if numeric {
                found.push((begin, end, candidate.to_owned()));
            }
        } else {
            index += 1;
        }
    }
    found
}

fn is_public(address: &str) -> bool {
    let first = address.split('.').next().unwrap_or_default();
    !(address.starts_with("192.0.2.")
        || address.starts_with("198.51.100.")
        || address.starts_with("203.0.113.")
        || first == "127"
        || first == "0"
        || first == "255")
}

fn macs(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut index = 0;
    while index + 17 <= bytes.len() {
        let window = &bytes[index..index + 17];
        let shaped = window.iter().enumerate().all(|(position, byte)| {
            if position % 3 == 2 { *byte == b':' } else { byte.is_ascii_hexdigit() }
        });
        let boundary = (index == 0 || !bytes[index - 1].is_ascii_hexdigit())
            && bytes.get(index + 17).is_none_or(|byte| !byte.is_ascii_hexdigit());
        if shaped
            && boundary
            && window != DOCUMENTATION_MAC.as_bytes()
            && window != b"00:00:00:00:00:00"
        {
            found.push((index, index + 17));
            index += 17;
        } else {
            index += 1;
        }
    }
    found
}

pub fn scrub(text: &str, identity: &Identity) -> String {
    let mut result = text.to_owned();
    for (_, secret) in identity.secrets() {
        let replacement = if secret == identity.machine_id {
            "0".repeat(secret.len())
        } else if secret == identity.home {
            "/home/user".to_owned()
        } else if secret == identity.hostname {
            "host".to_owned()
        } else {
            "user".to_owned()
        };
        result = result.replace(secret, &replacement);
    }
    for (begin, end, address) in dotted_quads(&result).into_iter().rev() {
        if is_public(&address) {
            result.replace_range(begin..end, DOCUMENTATION_ADDRESS);
        }
    }
    for (begin, end) in macs(&result).into_iter().rev() {
        result.replace_range(begin..end, DOCUMENTATION_MAC);
    }
    result
}

pub fn leaks(text: &str, identity: &Identity) -> Vec<String> {
    let mut found = Vec::new();
    for (name, secret) in identity.secrets() {
        if text.contains(secret) {
            found.push(format!("the {name} appears"));
        }
    }
    for (_, _, address) in dotted_quads(text) {
        if is_public(&address) {
            found.push(format!("the address {address} appears"));
        }
    }
    if !macs(text).is_empty() {
        found.push("a hardware address appears".to_owned());
    }
    found
}

#[cfg(test)]
mod tests {
    use super::{leaks, scrub};
    use crate::snapshot::Identity;

    fn identity() -> Identity {
        Identity {
            hostname: "workstation-7".to_owned(),
            machine_id: "0123456789abcdef0123456789abcdef".to_owned(),
            user: "alice".to_owned(),
            home: "/home/alice".to_owned(),
        }
    }

    #[test]
    fn every_identity_is_replaced() {
        let text = "workstation-7 0123456789abcdef0123456789abcdef /home/alice/data alice";
        let clean = scrub(text, &identity());
        assert_eq!(clean, "host 00000000000000000000000000000000 /home/user/data user");
        assert_eq!(leaks(&clean, &identity()), Vec::<String>::new());
    }

    #[test]
    fn addresses_and_hardware_addresses_are_masked() {
        let text = "inet 10.1.2.3 and 8.8.4.4 lo 127.0.0.1 doc 192.0.2.9 mac aa:bb:cc:dd:ee:ff end";
        let clean = scrub(text, &identity());
        assert_eq!(
            clean,
            "inet 192.0.2.1 and 192.0.2.1 lo 127.0.0.1 doc 192.0.2.9 mac 00:00:5e:00:53:00 end"
        );
        assert_eq!(leaks(&clean, &identity()), Vec::<String>::new());
    }

    #[test]
    fn the_leak_check_names_what_it_found() {
        let found = leaks("x alice 10.9.8.7 aa:bb:cc:dd:ee:ff", &identity());
        assert_eq!(found.len(), 3);
        assert!(found.iter().any(|item| item.contains("user name")));
    }

    #[test]
    fn version_numbers_and_short_text_are_not_addresses() {
        let text = "kernel 6.8.0 version 1.2.3 values 1.2.3.4.5 300.1.1.1";
        assert_eq!(scrub(text, &identity()), text);
    }

    #[test]
    fn an_empty_identity_changes_nothing() {
        let empty = Identity::default();
        assert_eq!(scrub("plain text", &empty), "plain text");
    }
}
