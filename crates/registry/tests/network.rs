#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use support::{
    Pack, Server, announced, key, keyring, names, ok, options, other_key, pack, redirect,
    serve_pack, small_pack, status,
};
use sysora_registry::{
    Cache, HttpFetcher, Limits, Origin, PullError, PullOptions, Source, pull_remote,
};
use sysora_trust::{Keyring, PackSignature};

const PREFIX: &str = "/packs/1.0.0/";

fn remote_of(server: &Server) -> sysora_registry::Remote {
    match Source::parse(&server.url("/packs"), Some("1.0.0")).unwrap() {
        Source::Remote(remote) => remote,
        other => panic!("{other:?}"),
    }
}

fn serve(pack: Pack) -> Server {
    Server::start(move |_, path| serve_pack(&pack, PREFIX, path))
}

fn run(
    server: &Server,
    settings: &PullOptions,
    staging: &Path,
) -> Result<sysora_registry::Pulled, PullError> {
    let remote = remote_of(server);
    let mut fetcher =
        HttpFetcher::new(remote.clone(), settings.allowed_hosts.clone(), settings.timeout);
    pull_remote(&remote, "1.0.0", Some(&mut fetcher), settings, staging)
}

fn staging(root: &Path) -> std::path::PathBuf {
    let dir = root.join("staging");
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_signed_pack_is_pulled_over_http() {
    let temp = tempfile::tempdir().unwrap();
    let server = serve(small_pack(Some(&key())));
    let pulled = run(&server, &options(keyring(&key())), &staging(temp.path())).unwrap();
    assert!(matches!(pulled.signature, PackSignature::Valid(_)));
    assert_eq!(pulled.origin, Origin::Network);
    assert_eq!(
        names(&temp.path().join("staging")),
        ["m0.safetensors", "manifest.toml", "manifest.toml.sig"]
    );
}

#[test]
fn an_unsigned_pack_is_pulled_with_its_digest_and_the_missing_signature_leaves_no_file() {
    let temp = tempfile::tempdir().unwrap();
    let unsigned = small_pack(None);
    let server = serve(unsigned.clone());
    let mut settings = options(Keyring::new(Vec::new()));
    let error = run(&server, &settings, &staging(temp.path())).unwrap_err();
    assert!(matches!(error, PullError::Unsigned), "{error}");
    fs::remove_dir_all(temp.path().join("staging")).unwrap();
    settings.allow_unsigned = Some(sysora_models::sha256_hex(&unsigned.manifest));
    let pulled = run(&server, &settings, &staging(temp.path())).unwrap();
    assert_eq!(pulled.signature, PackSignature::Unsigned);
    assert_eq!(names(&temp.path().join("staging")), ["m0.safetensors", "manifest.toml"]);
}

#[test]
fn a_tampered_manifest_and_a_foreign_signature_are_refused() {
    let temp = tempfile::tempdir().unwrap();
    let mut tampered = small_pack(Some(&key()));
    tampered.manifest.extend_from_slice(b"\nextra = 1\n");
    let server = serve(tampered);
    let error = run(&server, &options(keyring(&key())), &staging(temp.path())).unwrap_err();
    assert!(matches!(error, PullError::Signature(_)), "{error}");
    drop(server);

    let temp = tempfile::tempdir().unwrap();
    let server = serve(small_pack(Some(&other_key())));
    let error = run(&server, &options(keyring(&key())), &staging(temp.path())).unwrap_err();
    assert!(matches!(error, PullError::Signature(_)), "{error}");
}

#[test]
fn a_weight_file_changed_on_the_server_fails_the_hash_check() {
    let temp = tempfile::tempdir().unwrap();
    let mut changed = small_pack(Some(&key()));
    changed.files[0].1 = b"weights of another model".to_vec();
    let server = serve(changed);
    let error = run(&server, &options(keyring(&key())), &staging(temp.path())).unwrap_err();
    assert!(matches!(error, PullError::Hashes(_)), "{error}");
}

#[test]
fn a_truncated_body_is_an_error() {
    let temp = tempfile::tempdir().unwrap();
    let content = small_pack(Some(&key()));
    let server = Server::start(move |method, path| {
        if path.ends_with("m0.safetensors") && method == "GET" {
            return announced(content.files[0].1.len(), &content.files[0].1[..4]);
        }
        serve_pack(&content, PREFIX, path)
    });
    let error = run(&server, &options(keyring(&key())), &staging(temp.path())).unwrap_err();
    assert!(matches!(error, PullError::Truncated { .. } | PullError::Fetch { .. }), "{error}");
}

#[test]
fn an_announced_size_over_the_budget_is_refused_before_any_weight_is_downloaded() {
    let temp = tempfile::tempdir().unwrap();
    let content = pack(Some(&key()), &[vec![1; 600], vec![2; 600]]);
    let gets = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&gets);
    let server = Server::start(move |method, path| {
        if method == "GET" && path.ends_with(".safetensors") {
            counter.fetch_add(1, Ordering::Relaxed);
        }
        serve_pack(&content, PREFIX, path)
    });
    let mut settings = options(keyring(&key()));
    settings.limits = Limits::for_budget(1000);
    let error = run(&server, &settings, &staging(temp.path())).unwrap_err();
    assert!(matches!(error, PullError::Budget { .. }), "{error}");
    assert_eq!(gets.load(Ordering::Relaxed), 0);
}

#[test]
fn a_body_longer_than_it_announced_is_cut_at_the_limit() {
    let temp = tempfile::tempdir().unwrap();
    let content = small_pack(Some(&key()));
    let server = Server::start(move |method, path| {
        if path.ends_with("m0.safetensors") && method == "GET" {
            return ok(&vec![3_u8; 4 << 20]);
        }
        if path.ends_with("m0.safetensors") {
            return status(200);
        }
        serve_pack(&content, PREFIX, path)
    });
    let error = run(&server, &options(keyring(&key())), &staging(temp.path())).unwrap_err();
    assert!(matches!(error, PullError::TooLarge { .. }), "{error}");
}

#[test]
fn a_redirect_to_another_host_needs_permission() {
    let temp = tempfile::tempdir().unwrap();
    let content = small_pack(Some(&key()));
    let target = serve(content);
    let port = target.port();
    let front =
        Server::start(move |_, path| redirect(302, &format!("http://localhost:{port}{path}")));
    let error = run(&front, &options(keyring(&key())), &staging(temp.path())).unwrap_err();
    assert!(matches!(error, PullError::Redirect(_)), "{error}");
    assert!(error.to_string().contains("--allow-host localhost"), "{error}");

    let temp = tempfile::tempdir().unwrap();
    let mut settings = options(keyring(&key()));
    settings.allowed_hosts = vec!["localhost".to_owned()];
    let pulled = run(&front, &settings, &staging(temp.path())).unwrap();
    assert!(matches!(pulled.signature, PackSignature::Valid(_)));
}

#[test]
fn a_relative_redirect_stays_on_the_same_host() {
    let temp = tempfile::tempdir().unwrap();
    let content = small_pack(Some(&key()));
    let server = Server::start(move |_, path| {
        if let Some(name) = path.strip_prefix(PREFIX) {
            return redirect(302, &format!("/mirror/{name}"));
        }
        serve_pack(&content, "/mirror/", path)
    });
    let pulled = run(&server, &options(keyring(&key())), &staging(temp.path())).unwrap();
    assert!(matches!(pulled.signature, PackSignature::Valid(_)));
}

#[test]
fn redirect_tricks_are_refused() {
    for location in [
        "other/file",
        "//evil.example.com/file",
        "ftp://127.0.0.1/file",
        "http://user:pass@127.0.0.1/file",
        "http://203.0.113.9/file",
        "https://models.example.com/file",
    ] {
        let temp = tempfile::tempdir().unwrap();
        let target = location.to_owned();
        let server = Server::start(move |_, _| redirect(301, &target));
        let error = run(&server, &options(keyring(&key())), &staging(temp.path())).unwrap_err();
        assert!(matches!(error, PullError::Redirect(_)), "{location}: {error}");
    }
}

#[test]
fn too_many_redirects_are_refused() {
    let temp = tempfile::tempdir().unwrap();
    let server = Server::start(|_, path| redirect(302, &format!("{path}x")));
    let error = run(&server, &options(keyring(&key())), &staging(temp.path())).unwrap_err();
    assert!(matches!(error, PullError::Redirect(_)), "{error}");
    assert!(error.to_string().contains("more than 3"), "{error}");
}

#[test]
fn server_errors_and_a_missing_manifest_are_reported() {
    let temp = tempfile::tempdir().unwrap();
    let server = Server::start(|_, _| status(500));
    let error = run(&server, &options(keyring(&key())), &staging(temp.path())).unwrap_err();
    assert!(matches!(error, PullError::Fetch { .. }), "{error}");
    drop(server);
    let temp = tempfile::tempdir().unwrap();
    let server = Server::start(|_, _| status(404));
    let error = run(&server, &options(keyring(&key())), &staging(temp.path())).unwrap_err();
    assert!(matches!(error, PullError::NotFound { .. }), "{error}");
}

#[test]
fn the_cache_serves_an_offline_pull_and_a_corrupt_entry_is_discarded() {
    let temp = tempfile::tempdir().unwrap();
    let cache_dir = temp.path().join("cache");
    let server = serve(small_pack(Some(&key())));
    let mut settings = options(keyring(&key()));
    settings.cache = Some(Cache::new(&cache_dir));
    let remote = remote_of(&server);
    let first = run(&server, &settings, &staging(temp.path())).unwrap();
    assert_eq!(first.origin, Origin::Network);
    drop(server);

    settings.offline = true;
    let second = temp.path().join("second");
    fs::create_dir_all(&second).unwrap();
    let cached = pull_remote(&remote, "1.0.0", None, &settings, &second).unwrap();
    assert_eq!(cached.origin, Origin::Cache);
    assert_eq!(cached.manifest_sha256, first.manifest_sha256);

    let entry = settings.cache.as_ref().unwrap().entry(remote.label(), "1.0.0");
    fs::write(entry.join("m0.safetensors"), b"tampered in the cache").unwrap();
    let third = temp.path().join("third");
    fs::create_dir_all(&third).unwrap();
    let error = pull_remote(&remote, "1.0.0", None, &settings, &third).unwrap_err();
    assert!(matches!(error, PullError::NotCached(_)), "{error}");
    assert!(!entry.exists());
}

#[test]
fn an_offline_pull_without_a_cache_entry_fails() {
    let temp = tempfile::tempdir().unwrap();
    let mut settings = options(keyring(&key()));
    settings.cache = Some(Cache::new(temp.path().join("cache")));
    settings.offline = true;
    let Source::Remote(remote) = Source::parse("http://127.0.0.1:9/packs", Some("1.0.0")).unwrap()
    else {
        panic!()
    };
    let error = pull_remote(&remote, "1.0.0", None, &settings, &staging(temp.path())).unwrap_err();
    assert!(matches!(error, PullError::NotCached(_)), "{error}");
}
