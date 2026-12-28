#![allow(clippy::unwrap_used)]

mod support;

use std::fs;
use std::io::Write;
use std::path::Path;

use flate2::Compression;
use flate2::write::GzEncoder;
use support::{Pack, key, keyring, names, options, small_pack};
use sysora_registry::{Limits, Origin, PullError, pull_archive, unpack};
use sysora_trust::PackSignature;

fn entry(name: &str, kind: u8, data: &[u8], link: &str) -> Vec<u8> {
    let mut header = [0_u8; 512];
    header[..name.len()].copy_from_slice(name.as_bytes());
    header[100..107].copy_from_slice(b"0000644");
    header[108..115].copy_from_slice(b"0000000");
    header[116..123].copy_from_slice(b"0000000");
    header[124..135].copy_from_slice(format!("{:011o}", data.len()).as_bytes());
    header[136..147].copy_from_slice(b"00000000000");
    header[148..156].copy_from_slice(b"        ");
    header[156] = kind;
    header[157..157 + link.len()].copy_from_slice(link.as_bytes());
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    let sum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
    header[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
    let mut out = header.to_vec();
    out.extend_from_slice(data);
    out.resize(out.len().div_ceil(512) * 512, 0);
    out
}

fn file(name: &str, data: &[u8]) -> Vec<u8> {
    entry(name, b'0', data, "")
}

fn finish(mut parts: Vec<Vec<u8>>) -> Vec<u8> {
    parts.push(vec![0_u8; 1024]);
    parts.concat()
}

fn of_pack(pack: &Pack, prefix: &str) -> Vec<Vec<u8>> {
    let mut parts = vec![file(&format!("{prefix}manifest.toml"), &pack.manifest)];
    if let Some(signature) = &pack.signature {
        parts.push(file(&format!("{prefix}manifest.toml.sig"), signature.as_bytes()));
    }
    for (name, bytes) in &pack.files {
        parts.push(file(&format!("{prefix}{name}"), bytes));
    }
    parts
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

fn unpack_bytes(bytes: &[u8], dir: &Path) -> Result<(), PullError> {
    unpack(bytes, dir, &Limits::for_budget(1 << 20))
}

fn refused(bytes: &[u8]) -> String {
    let temp = tempfile::tempdir().unwrap();
    let dest = temp.path().join("out");
    fs::create_dir_all(&dest).unwrap();
    let error = unpack_bytes(bytes, &dest).unwrap_err();
    assert!(matches!(error, PullError::Archive(_)), "{error}");
    error.to_string()
}

#[test]
fn a_flat_tar_and_a_gzip_tar_with_one_top_directory_are_pulled() {
    let temp = tempfile::tempdir().unwrap();
    let signed = small_pack(Some(&key()));
    let flat = temp.path().join("flat.tar");
    fs::write(&flat, finish(of_pack(&signed, ""))).unwrap();
    let nested = temp.path().join("nested.tgz");
    let mut parts = vec![entry("pack/", b'5', b"", "")];
    parts.extend(of_pack(&signed, "pack/"));
    fs::write(&nested, gzip(&finish(parts))).unwrap();
    for (index, archive) in [flat, nested].iter().enumerate() {
        let staging = temp.path().join(format!("staging{index}"));
        fs::create_dir_all(&staging).unwrap();
        let pulled = pull_archive(archive, &options(keyring(&key())), &staging).unwrap();
        assert!(matches!(pulled.signature, PackSignature::Valid(_)));
        assert_eq!(pulled.origin, Origin::Local);
        assert_eq!(names(&staging), ["m0.safetensors", "manifest.toml", "manifest.toml.sig"]);
    }
}

#[test]
fn links_devices_and_extended_headers_are_refused() {
    for kind in *b"21346xgLK" {
        let bytes = finish(vec![entry("a", kind, b"", "target")]);
        refused(&bytes);
    }
}

#[test]
fn paths_that_leave_the_directory_are_refused() {
    for name in ["../escape", "/etc/escape", "a/../../escape", "dir\\file", "a/./b", ""] {
        let bytes = finish(vec![file(name, b"x")]);
        refused(&bytes);
    }
}

#[test]
fn nothing_is_written_outside_the_destination() {
    let temp = tempfile::tempdir().unwrap();
    let dest = temp.path().join("out");
    fs::create_dir_all(&dest).unwrap();
    let bytes = finish(vec![file("../escape", b"x")]);
    assert!(unpack_bytes(&bytes, &dest).is_err());
    assert_eq!(names(temp.path()), ["out"]);
    assert_eq!(names(&dest).len(), 0);
}

#[test]
fn duplicate_names_and_two_top_directories_are_refused() {
    refused(&finish(vec![file("a", b"1"), file("a", b"2")]));
    refused(&finish(vec![file("one/a", b"1"), file("two/b", b"2")]));
    refused(&finish(vec![file("one/two/a", b"1")]));
}

#[test]
fn a_bad_checksum_and_a_missing_end_marker_are_refused() {
    let mut broken = file("a", b"x");
    broken[148] = b'9';
    refused(&finish(vec![broken]));
    refused(&file("a", b"x"));
}

#[test]
fn an_archive_larger_than_the_budget_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let dest = temp.path().join("out");
    fs::create_dir_all(&dest).unwrap();
    let bytes = finish(vec![file("a", &[7_u8; 4096])]);
    let error = unpack(&bytes[..], &dest, &Limits::for_budget(1000)).unwrap_err();
    assert!(matches!(error, PullError::Archive(_) | PullError::TooLarge { .. }), "{error}");
    assert_eq!(names(&dest).iter().filter(|name| name.as_str() == "a").count(), 0);
}

#[test]
fn a_gzip_bomb_is_refused_quickly() {
    let temp = tempfile::tempdir().unwrap();
    let dest = temp.path().join("out");
    fs::create_dir_all(&dest).unwrap();
    let mut stream = entry("a", b'0', &vec![7_u8; 1 << 20], "");
    stream.extend(std::iter::repeat_n(7_u8, 64 << 20));
    let bomb = gzip(&stream);
    assert!(bomb.len() < 1 << 20);
    let started = std::time::Instant::now();
    let error = unpack(&bomb[..], &dest, &Limits::for_budget(1 << 20)).unwrap_err();
    assert!(matches!(error, PullError::Archive(_)), "{error}");
    assert!(started.elapsed().as_secs() < 5);
}

#[test]
fn a_signed_archive_with_a_changed_file_fails_the_hash_check() {
    let temp = tempfile::tempdir().unwrap();
    let mut changed = small_pack(Some(&key()));
    changed.files[0].1 = b"weights of another model".to_vec();
    let archive = temp.path().join("pack.tar");
    fs::write(&archive, finish(of_pack(&changed, ""))).unwrap();
    let staging = temp.path().join("staging");
    fs::create_dir_all(&staging).unwrap();
    let error = pull_archive(&archive, &options(keyring(&key())), &staging).unwrap_err();
    assert!(matches!(error, PullError::Hashes(_)), "{error}");
}
