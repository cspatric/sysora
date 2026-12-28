#![allow(clippy::unwrap_used, clippy::print_stdout)]

use std::fs;
use std::process::Command;

use sysora_trust::{Keyring, SigningKey};

const PKCS8_PREFIX: [u8; 16] = [
    0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20,
];
const SEED: [u8; 32] = [7; 32];

fn openssl_available() -> bool {
    Command::new("openssl").arg("version").output().is_ok_and(|output| output.status.success())
}

#[test]
fn a_signature_made_by_openssl_verifies() {
    if !openssl_available() {
        println!("SKIPPED: openssl is not installed, the interoperability check did not run");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let key = dir.path().join("key.der");
    let message = dir.path().join("message");
    let signature = dir.path().join("message.sig");
    let mut der = PKCS8_PREFIX.to_vec();
    der.extend_from_slice(&SEED);
    fs::write(&key, der).unwrap();
    fs::write(&message, b"schema = 1\nname = \"example\"\n").unwrap();
    let status = Command::new("openssl")
        .args(["pkeyutl", "-sign", "-rawin", "-keyform", "DER", "-inkey"])
        .arg(&key)
        .arg("-in")
        .arg(&message)
        .arg("-out")
        .arg(&signature)
        .status()
        .unwrap();
    assert!(status.success());
    let raw = fs::read(&signature).unwrap();
    assert_eq!(raw.len(), 64);
    let text = hex_of(&raw);
    let keyring = Keyring::new(vec![SigningKey::from_seed(SEED).public()]);
    assert!(keyring.verify(&fs::read(&message).unwrap(), &text).is_ok());
    assert!(keyring.verify(b"other", &text).is_err());
}

#[test]
fn our_signature_has_the_same_bytes_as_openssl_for_the_same_key_and_message() {
    if !openssl_available() {
        println!("SKIPPED: openssl is not installed, the interoperability check did not run");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let key = dir.path().join("key.der");
    let message = dir.path().join("message");
    let signature = dir.path().join("message.sig");
    let mut der = PKCS8_PREFIX.to_vec();
    der.extend_from_slice(&SEED);
    fs::write(&key, der).unwrap();
    fs::write(&message, b"payload").unwrap();
    let status = Command::new("openssl")
        .args(["pkeyutl", "-sign", "-rawin", "-keyform", "DER", "-inkey"])
        .arg(&key)
        .arg("-in")
        .arg(&message)
        .arg("-out")
        .arg(&signature)
        .status()
        .unwrap();
    assert!(status.success());
    let theirs = hex_of(&fs::read(&signature).unwrap());
    assert_eq!(SigningKey::from_seed(SEED).sign(b"payload"), theirs);
}

fn hex_of(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(char::from(DIGITS[usize::from(byte >> 4)]));
        text.push(char::from(DIGITS[usize::from(byte & 15)]));
    }
    text
}
