#![cfg(feature = "registry-http")]
#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
mod support;

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use support::{Fixture, sysora_with, text};
use sysora_models::sha256_hex;
use sysora_trust::SigningKey;

const MANIFEST: &str = r#"schema = 1
name = "test-pack"
version = "0.0.1"

[[model]]
id = "nano-memory"
tier = "nano"
domain = "memory"
file = "nano-memory.safetensors"
sha256 = "DIGEST"
architecture = "mlp"
activations = ["sigmoid"]
license = "Apache-2.0"
thresholds = { warning = 0.7, critical = 0.9 }

[model.input]
window = 2

[[model.input.features]]
series = "mem.used_percent"
mean = 50.0
std = 10.0
"#;

fn serve(files: HashMap<String, Vec<u8>>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut request = Vec::new();
            let mut byte = [0_u8; 1];
            while !request.ends_with(b"\r\n\r\n") {
                if stream.read(&mut byte).unwrap_or(0) == 0 {
                    break;
                }
                request.push(byte[0]);
            }
            let text = String::from_utf8_lossy(&request).into_owned();
            let path = text.split_whitespace().nth(1).unwrap_or("").to_owned();
            let head = text.starts_with("HEAD");
            let response = match files.get(&path) {
                Some(body) => {
                    let mut out = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                    .into_bytes();
                    if !head {
                        out.extend_from_slice(body);
                    }
                    out
                }
                None => {
                    b"HTTP/1.1 404 X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
                }
            };
            let _ = stream.write_all(&response);
        }
    });
    port
}

#[test]
fn a_signed_pack_is_pulled_installed_and_then_served_from_the_cache() {
    let key = SigningKey::from_seed([5; 32]);
    let weights = b"weights of a model".to_vec();
    let manifest = MANIFEST.replace("DIGEST", &sha256_hex(&weights)).into_bytes();
    let mut files = HashMap::new();
    files.insert("/packs/1.0.0/manifest.toml".to_owned(), manifest.clone());
    files.insert("/packs/1.0.0/manifest.toml.sig".to_owned(), key.sign(&manifest).into_bytes());
    files.insert("/packs/1.0.0/nano-memory.safetensors".to_owned(), weights);
    let port = serve(files);

    let fixture = Fixture::new();
    let installed = fixture.root().join("installed");
    let cache = fixture.root().join("cache");
    let trust = format!("[trust]\nkeys = [\"{}\"]\nrequire_signed_models = true\n", key.public());
    let config = fixture.config_with_models(
        &format!("[models]\nenabled = true\ndir = \"{}\"", installed.display()),
        &trust,
    );
    let url = format!("http://127.0.0.1:{port}/packs");
    let args = [
        "models",
        "pull",
        url.as_str(),
        "--revision",
        "1.0.0",
        "--cache-dir",
        cache.to_str().unwrap(),
    ];
    let output = sysora_with(&config, &args);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(text(&output.stdout).contains("from network"), "{}", text(&output.stdout));
    assert!(installed.join("nano-memory.safetensors").exists());

    let mut offline = args.to_vec();
    offline.extend(["--offline", "--force"]);
    let output = sysora_with(&config, &offline);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(text(&output.stdout).contains("from cache"), "{}", text(&output.stdout));
    assert!(fs::read_dir(&cache).unwrap().count() > 0);
}
