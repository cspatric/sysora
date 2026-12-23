use serde::{Deserialize, Serialize};

pub const EXCERPT_BYTES: usize = 256;

const SCAN_BYTES: usize = 16 * 1024;
const REDACTED: &str = "[REDACTED]";
const REDACTED_PEM: &str = "[REDACTED:pem]";
const ELLIPSIS: &str = "…";
const SENSITIVE_WORDS: [&str; 16] = [
    "password",
    "passwd",
    "passphrase",
    "pwd",
    "secret",
    "token",
    "apikey",
    "api_key",
    "api-key",
    "access_key",
    "accesskey",
    "private_key",
    "privatekey",
    "credential",
    "cookie",
    "authorization",
];
const SCHEMES: [&str; 4] = ["bearer", "basic", "digest", "token"];
const TOKEN_PREFIXES: [&str; 7] = ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_", "glpat-"];
const PIECE_DELIMITERS: [char; 4] = ['&', ';', ',', '?'];
const BARE_SEPARATORS: [&str; 4] = ["=", ":", ":=", "=>"];
const KEY_TRIM: [char; 5] = ['"', '\'', '-', '{', '['];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Excerpt {
    pub text: String,
    pub truncated: bool,
    pub redactions: u32,
}

impl Excerpt {
    pub fn of(untrusted: &str, limit: usize) -> Self {
        let (head, cut) = take_bytes(untrusted, SCAN_BYTES);
        let normalized = normalize(head);
        let mut scrubber = Scrubber::default();
        let hidden = scrubber.run(&normalized);
        let (text, shortened) = shorten(&hidden, limit);
        Self { text, truncated: cut || shortened, redactions: scrubber.count }
    }
}

pub fn clean_text(text: &str, limit: usize) -> String {
    let normalized = normalize(take_bytes(text, limit.saturating_mul(2)).0);
    shorten(&normalized, limit).0
}

fn boundary_at_or_before(text: &str, index: usize) -> usize {
    let mut end = index.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    end
}

fn take_bytes(text: &str, limit: usize) -> (&str, bool) {
    if text.len() <= limit {
        return (text, false);
    }
    (&text[..boundary_at_or_before(text, limit)], true)
}

fn normalize(text: &str) -> String {
    let mut normalized = String::with_capacity(text.len());
    let mut space = false;
    for character in text.chars() {
        if character.is_control() || character.is_whitespace() {
            space = true;
            continue;
        }
        if space && !normalized.is_empty() {
            normalized.push(' ');
        }
        space = false;
        normalized.push(character);
    }
    normalized
}

fn shorten(text: &str, limit: usize) -> (String, bool) {
    if text.len() <= limit {
        return (text.to_owned(), false);
    }
    let room = limit.saturating_sub(ELLIPSIS.len());
    let mut shortened = text[..boundary_at_or_before(text, room)].to_owned();
    if limit >= ELLIPSIS.len() {
        shortened.push_str(ELLIPSIS);
    }
    (shortened, true)
}

#[derive(Default)]
struct Scrubber {
    count: u32,
    in_pem: bool,
    seen_end: bool,
    hide_next: u8,
    pending_key: bool,
}

impl Scrubber {
    fn run(&mut self, text: &str) -> String {
        let words: Vec<String> = text.split(' ').filter_map(|word| self.word(word)).collect();
        words.join(" ")
    }

    fn word(&mut self, word: &str) -> Option<String> {
        if word.is_empty() {
            return None;
        }
        if self.in_pem {
            self.skip_pem(word);
            return None;
        }
        if word.contains("-----BEGIN") {
            self.in_pem = true;
            self.seen_end = false;
            self.count += 1;
            return Some(REDACTED_PEM.to_owned());
        }
        if self.hide_next > 0 {
            return Some(self.hidden(word));
        }
        if self.pending_key {
            self.pending_key = false;
            if BARE_SEPARATORS.contains(&word) {
                self.hide_next = 1;
                return Some(word.to_owned());
            }
        }
        self.pending_key = is_bare_key(word);
        Some(self.pieces(word))
    }

    fn skip_pem(&mut self, word: &str) {
        if word.starts_with("-----END") {
            self.seen_end = true;
        }
        if self.seen_end && word.ends_with("-----") && word.len() > 5 {
            self.in_pem = false;
            self.seen_end = false;
        }
    }

    fn hidden(&mut self, word: &str) -> String {
        let lowered = word.to_ascii_lowercase();
        let plain = lowered.trim_matches(|character: char| !character.is_ascii_alphanumeric());
        if self.hide_next == 2 && SCHEMES.contains(&plain) {
            self.hide_next = 1;
            return word.to_owned();
        }
        self.hide_next = 0;
        self.count += 1;
        REDACTED.to_owned()
    }

    fn pieces(&mut self, word: &str) -> String {
        let mut rebuilt = String::with_capacity(word.len());
        let mut start = 0;
        for (index, character) in word.char_indices() {
            if PIECE_DELIMITERS.contains(&character) {
                let end = index + character.len_utf8();
                rebuilt.push_str(&self.piece(&word[start..end]));
                start = end;
            }
        }
        rebuilt.push_str(&self.piece(&word[start..]));
        rebuilt
    }

    fn piece(&mut self, piece: &str) -> String {
        if piece.is_empty() {
            return String::new();
        }
        if let Some(redacted) = self.url_userinfo(piece) {
            return redacted;
        }
        if let Some(index) = separator_index(piece) {
            let key = piece[..index].trim_matches(KEY_TRIM);
            if is_sensitive_key(key) {
                let value = &piece[index + 1..];
                if value.trim_matches(|c: char| !c.is_ascii_alphanumeric()).is_empty() {
                    self.hide_next = 2;
                    return piece.to_owned();
                }
                self.count += 1;
                return format!("{}{REDACTED}", &piece[..=index]);
            }
        }
        let core = piece.trim_matches(|c: char| {
            !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+' | '/' | '=' | '.'))
        });
        if !core.is_empty() && looks_like_secret(core) {
            self.count += 1;
            return piece.replacen(core, REDACTED, 1);
        }
        piece.to_owned()
    }

    fn url_userinfo(&mut self, piece: &str) -> Option<String> {
        let scheme_end = piece.find("://")? + 3;
        let rest = &piece[scheme_end..];
        let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let at = rest[..authority_end].rfind('@')?;
        self.count += 1;
        Some(format!("{}{REDACTED}{}", &piece[..scheme_end], &rest[at..]))
    }
}

fn separator_index(piece: &str) -> Option<usize> {
    let bytes = piece.as_bytes();
    bytes.iter().enumerate().find_map(|(index, byte)| match byte {
        b'=' if index > 0 => Some(index),
        b':' if index > 0 && bytes.get(index + 1) != Some(&b'/') => Some(index),
        _ => None,
    })
}

fn is_bare_key(word: &str) -> bool {
    let key = word.trim_matches(KEY_TRIM);
    separator_index(key).is_none() && is_sensitive_key(key)
}

fn is_sensitive_key(key: &str) -> bool {
    let lowered = key.to_ascii_lowercase();
    SENSITIVE_WORDS.iter().any(|word| lowered.contains(word))
}

fn looks_like_secret(token: &str) -> bool {
    let length = token.len();
    let prefixed = TOKEN_PREFIXES.iter().any(|prefix| token.starts_with(prefix)) && length >= 12;
    let cloud_key = (token.starts_with("AKIA") || token.starts_with("ASIA"))
        && length >= 16
        && token.bytes().all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit());
    let chat_token = token.starts_with("xox")
        && token.as_bytes().get(3).is_some_and(|byte| b"abposr".contains(byte))
        && token.as_bytes().get(4) == Some(&b'-');
    let api_key =
        (token.starts_with("sk-") && length >= 20) || (token.starts_with("AIza") && length >= 30);
    let jwt = token.starts_with("eyJ") && token.matches('.').count() >= 2;
    prefixed || cloud_key || chat_token || api_key || jwt || is_opaque(token)
}

fn is_opaque(token: &str) -> bool {
    if token.len() < 32 {
        return false;
    }
    let allowed =
        |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=' | b'_' | b'-');
    if !token.bytes().all(allowed) {
        return false;
    }
    let digits = token.bytes().any(|byte| byte.is_ascii_digit());
    let letters = token.bytes().any(|byte| byte.is_ascii_alphabetic());
    let hexadecimal = token.bytes().all(|byte| byte.is_ascii_hexdigit());
    (digits && letters) || hexadecimal
}

#[cfg(test)]
mod tests {
    use super::{EXCERPT_BYTES, Excerpt, clean_text};

    fn scrubbed(text: &str) -> String {
        Excerpt::of(text, 4096).text
    }

    #[test]
    fn harmless_text_passes_unchanged_apart_from_whitespace() {
        let excerpt = Excerpt::of("memory usage is high\ton  mount /var\n", EXCERPT_BYTES);
        assert_eq!(excerpt.text, "memory usage is high on mount /var");
        assert_eq!(excerpt.redactions, 0);
        assert!(!excerpt.truncated);
    }

    #[test]
    fn planted_secrets_do_not_survive() {
        let secrets = [
            ("password=hunter2hunter2", "hunter2hunter2"),
            ("Password: correct-horse-battery", "correct-horse-battery"),
            (r#"{"password":"s3cr3tValue","user":"a"}"#, "s3cr3tValue"),
            ("Authorization: Bearer abcDEF123456", "abcDEF123456"),
            ("authorization: Basic dXNlcjpwYXNzd29yZA==", "dXNlcjpwYXNzd29yZA"),
            ("api_key=live-abcdef123456", "live-abcdef123456"),
            ("key AKIAIOSFODNN7EXAMPLE found", "AKIAIOSFODNN7EXAMPLE"),
            ("token ghp_abcdefghijklmnopqrstuvwxyz0123456789", "ghp_abcdefghijklmnopqrstuvwxyz"),
            ("jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ4In0.c2lnbmF0dXJl end", "eyJhbGciOiJIUzI1NiJ9"),
            ("see https://deploy:p4ssw0rd@example.com/repo", "p4ssw0rd"),
            ("GET /x?a=1&token=zzzTop99&b=2", "zzzTop99"),
            (
                "digest 3b7f4e9a1c2d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b1c2d3e4f5a6b7c8d9e0f",
                "3b7f4e9a1c2d5e6f",
            ),
            ("slack xoxb-123456789012-abcdefghij", "xoxb-123456789012"),
            ("client_secret = abc123xyz789", "abc123xyz789"),
            ("password := hunter2hunter2", "hunter2hunter2"),
            ("\"token\" : \"abcdef123456\"", "abcdef123456"),
            ("--password=letmein99 --user=a", "letmein99"),
            ("cookie: session=abcdef123456", "abcdef123456"),
        ];
        for (input, secret) in secrets {
            let output = scrubbed(input);
            assert!(!output.contains(secret), "{input} -> {output}");
            assert!(output.contains("[REDACTED"), "{input} -> {output}");
        }
    }

    #[test]
    fn a_sensitive_word_in_prose_is_left_alone() {
        let text = "the token expired and the password policy was updated";
        let excerpt = Excerpt::of(text, 200);
        assert_eq!(excerpt.text, text);
        assert_eq!(excerpt.redactions, 0);
    }

    #[test]
    fn a_private_key_block_is_replaced_whole() {
        let text = "before -----BEGIN RSA PRIVATE KEY----- MIIEowIBAAKCAQEA1234 abcdef -----END RSA PRIVATE KEY----- after";
        assert_eq!(scrubbed(text), "before [REDACTED:pem] after");
        let open_ended = "x -----BEGIN PRIVATE KEY----- MIIEvQIBADANBgkq";
        assert_eq!(scrubbed(open_ended), "x [REDACTED:pem]");
    }

    #[test]
    fn a_secret_cut_by_the_limit_is_redacted_before_cutting() {
        let secret = "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8S9t0";
        let text = format!("{} {secret}", "x".repeat(20));
        let excerpt = Excerpt::of(&text, 40);
        assert!(!excerpt.text.contains("A1b2C3"), "{}", excerpt.text);
        assert!(excerpt.text.len() <= 40);
    }

    #[test]
    fn the_result_is_bounded_on_a_character_boundary_and_says_it_was_cut() {
        let text = "é".repeat(500);
        let excerpt = Excerpt::of(&text, EXCERPT_BYTES);
        assert!(excerpt.text.len() <= EXCERPT_BYTES);
        assert!(excerpt.truncated);
        assert!(excerpt.text.ends_with('…'));
        assert!(std::str::from_utf8(excerpt.text.as_bytes()).is_ok());
    }

    #[test]
    fn control_characters_and_newlines_become_single_spaces() {
        let excerpt = Excerpt::of("a\u{0}b\r\nc\u{1b}[31md", 100);
        assert_eq!(excerpt.text, "a b c [31md");
    }

    #[test]
    fn a_zero_or_tiny_limit_never_panics() {
        assert_eq!(Excerpt::of("abcdef", 0).text, "");
        assert_eq!(Excerpt::of("abcdef", 2).text.len(), 0);
        assert!(Excerpt::of("abcdef", 4).text.len() <= 4);
    }

    #[test]
    fn huge_input_is_scanned_only_in_part_and_flagged() {
        let excerpt = Excerpt::of(&"a ".repeat(100_000), EXCERPT_BYTES);
        assert!(excerpt.truncated);
    }

    #[test]
    fn clean_text_flattens_and_bounds_without_judging_content() {
        assert_eq!(clean_text("a\nb", 10), "a b");
        assert!(clean_text(&"z".repeat(100), 10).len() <= 10);
    }

    #[test]
    fn arbitrary_text_never_panics_and_always_fits() {
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let alphabet: Vec<char> =
            "aZ09=:&;,?/-_.+ \n\t\"'{}[]@é€-----BEGINEND passwordtokenBearer".chars().collect();
        for _ in 0..2_000 {
            let mut text = String::new();
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let length = usize::try_from(state % 400).unwrap();
            for _ in 0..length {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                text.push(
                    alphabet
                        [usize::try_from(state % u64::try_from(alphabet.len()).unwrap()).unwrap()],
                );
            }
            let excerpt = Excerpt::of(&text, 64);
            assert!(excerpt.text.len() <= 64, "{text:?}");
        }
    }
}
