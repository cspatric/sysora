use std::fs;
use std::os::unix::fs::PermissionsExt;

use sysora_secret::{Redactor, Resolver, Secret, SecretError, SecretRef};

const ROUNDS: u64 = 400;

#[cfg(test)]
mod random {
    pub struct Rng(u64);

    impl Rng {
        pub fn new(seed: u64) -> Self {
            Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
        }

        pub fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        pub fn below(&mut self, bound: usize) -> usize {
            usize::try_from(self.next() % u64::try_from(bound.max(1)).unwrap()).unwrap()
        }

        pub fn token(&mut self, alphabet: &[u8], length: usize) -> String {
            (0..length).map(|_| char::from(alphabet[self.below(alphabet.len())])).collect()
        }

        pub fn token_up_to(&mut self, alphabet: &[u8], longest: usize) -> String {
            let length = self.below(longest);
            self.token(alphabet, length)
        }
    }
}

const KEY_ALPHABET: &[u8] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_./+=\"\\";
const TEXT_ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz ,.:;\n\t{}[]\"'";

#[test]
fn a_registered_secret_never_survives_redaction_wherever_it_sits() {
    for seed in 0..ROUNDS {
        let mut rng = random::Rng::new(seed);
        let length = 8 + rng.below(56);
        let value = rng.token(KEY_ALPHABET, length);
        let secret = Secret::from_text(&value);
        let mut redactor = Redactor::new();
        assert!(redactor.watch(&secret));
        let before = rng.token_up_to(TEXT_ALPHABET, 40);
        let between = rng.token_up_to(TEXT_ALPHABET, 10);
        let after = rng.token_up_to(TEXT_ALPHABET, 40);
        let text = format!("{before}{value}{between}{value}{after}");
        assert!(redactor.contains(&text), "seed {seed}");
        let redacted = redactor.redact(&text);
        assert!(!redacted.contains(&value), "seed {seed}: {redacted}");
        assert!(!redactor.contains(&redacted), "seed {seed}: {redacted}");
        assert!(redacted.starts_with(&before) || redacted.starts_with(&before[..before.len()]));
    }
}

#[test]
fn text_without_a_secret_is_never_changed() {
    for seed in 0..ROUNDS {
        let mut rng = random::Rng::new(seed + 10_000);
        let value = rng.token(KEY_ALPHABET, 24);
        let mut redactor = Redactor::new();
        redactor.watch(&Secret::from_text(&value));
        let text = rng.token(TEXT_ALPHABET, 200);
        assert_eq!(redactor.redact(&text), text.as_str(), "seed {seed}");
    }
}

#[test]
fn a_text_that_is_not_a_reference_is_never_repeated_in_the_error() {
    for seed in 0..ROUNDS {
        let mut rng = random::Rng::new(seed + 20_000);
        let length = 12 + rng.below(40);
        let literal = rng.token(KEY_ALPHABET, length);
        let Err(error) = SecretRef::parse(&literal) else {
            continue;
        };
        let shown = format!("{error} {error:?}");
        assert!(!shown.contains(&literal), "seed {seed}: {shown}");
    }
}

#[test]
fn a_file_is_accepted_exactly_when_group_and_world_have_no_access() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("key");
    fs::write(&path, "sk-property-0123456789").unwrap();
    let resolver = Resolver::from_process();
    let reference = SecretRef::File(path.clone());
    for mode in 0o000..=0o777_u32 {
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        let outcome = resolver.resolve(&reference);
        let readable = mode & 0o400 != 0 || rustix::process::geteuid().is_root();
        let others_have_access = mode & 0o077 != 0;
        match (readable, others_have_access) {
            (false, _) => {
                assert!(
                    matches!(outcome, Err(SecretError::Open { .. })),
                    "mode {mode:o}: {outcome:?}"
                );
            }
            (true, true) => assert!(
                matches!(outcome, Err(SecretError::TooPermissive { .. })),
                "mode {mode:o}: {outcome:?}"
            ),
            (true, false) => assert!(outcome.is_ok(), "mode {mode:o}: {outcome:?}"),
        }
    }
}

#[test]
fn a_secret_read_from_a_reference_is_the_same_value_from_every_source() {
    let directory = tempfile::tempdir().unwrap();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
    for seed in 0..50 {
        let mut rng = random::Rng::new(seed + 30_000);
        let value =
            rng.token(b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789", 40);
        let file = directory.path().join(format!("key-{seed}"));
        fs::write(&file, format!("{value}\n")).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        let credentials = directory.path().to_str().unwrap().to_owned();
        let environment = value.clone();
        let resolver = Resolver::new(
            move |name| match name {
                "VALUE" => Some(environment.clone().into()),
                "CREDENTIALS_DIRECTORY" => Some(credentials.clone().into()),
                _ => None,
            },
            rustix::process::geteuid().as_raw(),
        );
        let from_env = resolver.resolve(&SecretRef::Environment("VALUE".to_owned())).unwrap();
        let from_file = resolver.resolve(&SecretRef::File(file)).unwrap();
        let from_credential =
            resolver.resolve(&SecretRef::Credential(format!("key-{seed}"))).unwrap();
        assert_eq!(from_env, from_file);
        assert_eq!(from_env, from_credential);
        assert!(from_env.matches(value.as_bytes()));
    }
}
