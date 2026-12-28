#![allow(dead_code)]

use std::fmt::Write as _;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use sysora_models::sha256_hex;
use sysora_registry::{Limits, PullOptions};
use sysora_trust::{Keyring, SigningKey};

pub fn key() -> SigningKey {
    SigningKey::from_seed([9; 32])
}

pub fn other_key() -> SigningKey {
    SigningKey::from_seed([10; 32])
}

pub fn keyring(key: &SigningKey) -> Keyring {
    Keyring::new(vec![key.public()])
}

pub fn options(keyring: Keyring) -> PullOptions {
    PullOptions::new(Limits::for_budget(1 << 20), keyring)
}

#[derive(Clone)]
pub struct Pack {
    pub manifest: Vec<u8>,
    pub signature: Option<String>,
    pub files: Vec<(String, Vec<u8>)>,
}

pub fn pack(sign_with: Option<&SigningKey>, weights: &[Vec<u8>]) -> Pack {
    let mut text = String::from("schema = 1\nname = \"test-pack\"\nversion = \"0.0.1\"\n");
    let mut files = Vec::new();
    for (index, weight) in weights.iter().enumerate() {
        let file = format!("m{index}.safetensors");
        write!(
            text,
            "\n[[model]]\nid = \"m{index}\"\ntier = \"nano\"\ndomain = \"memory\"\nfile = \"{file}\"\nsha256 = \"{}\"\narchitecture = \"mlp\"\nactivations = [\"sigmoid\"]\nlicense = \"Apache-2.0\"\nthresholds = {{ warning = 0.7, critical = 0.9 }}\n\n[model.input]\nwindow = 2\n\n[[model.input.features]]\nseries = \"mem.used_percent\"\nmean = 50.0\nstd = 10.0\n",
            sha256_hex(weight)
        )
        .unwrap();
        files.push((file, weight.clone()));
    }
    let manifest = text.into_bytes();
    let signature = sign_with.map(|key| key.sign(&manifest));
    Pack { manifest, signature, files }
}

pub fn small_pack(sign_with: Option<&SigningKey>) -> Pack {
    pack(sign_with, &[b"weights of a model".to_vec()])
}

pub fn write_dir(pack: &Pack, dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("manifest.toml"), &pack.manifest).unwrap();
    if let Some(signature) = &pack.signature {
        fs::write(dir.join("manifest.toml.sig"), signature).unwrap();
    }
    for (name, bytes) in &pack.files {
        fs::write(dir.join(name), bytes).unwrap();
    }
}

pub fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

pub fn ok(body: &[u8]) -> Vec<u8> {
    let mut response =
        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len())
            .into_bytes();
    response.extend_from_slice(body);
    response
}

pub fn announced(length: usize, body: &[u8]) -> Vec<u8> {
    let mut response =
        format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n")
            .into_bytes();
    response.extend_from_slice(body);
    response
}

pub fn status(code: u16) -> Vec<u8> {
    format!("HTTP/1.1 {code} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").into_bytes()
}

pub fn redirect(code: u16, location: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {code} X\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
    .into_bytes()
}

pub fn serve_pack(pack: &Pack, prefix: &str, path: &str) -> Vec<u8> {
    let name = path.strip_prefix(prefix).unwrap_or("");
    if name == "manifest.toml" {
        return ok(&pack.manifest);
    }
    if name == "manifest.toml.sig" {
        return pack.signature.as_ref().map_or_else(|| status(404), |sig| ok(sig.as_bytes()));
    }
    pack.files
        .iter()
        .find(|(file, _)| file == name)
        .map_or_else(|| status(404), |(_, bytes)| ok(bytes))
}

type Handler = dyn Fn(&str, &str) -> Vec<u8> + Send + Sync;

pub struct Server {
    port: u16,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    pub fn start(handler: impl Fn(&str, &str) -> Vec<u8> + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let handler: Arc<Handler> = Arc::new(handler);
        let flag = Arc::clone(&stop);
        let thread = thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let handler = Arc::clone(&handler);
                        thread::spawn(move || answer(stream, &*handler));
                    }
                    Err(_) => thread::sleep(Duration::from_millis(2)),
                }
            }
        });
        Self { port, stop, thread: Some(thread) }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn answer(mut stream: TcpStream, handler: &Handler) {
    stream.set_nonblocking(false).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut request = Vec::new();
    let mut byte = [0_u8; 1];
    while !request.ends_with(b"\r\n\r\n") {
        match stream.read(&mut byte) {
            Ok(1) => request.push(byte[0]),
            _ => return,
        }
    }
    let text = String::from_utf8_lossy(&request).into_owned();
    let mut parts = text.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");
    let mut response = handler(method, path);
    if method == "HEAD"
        && let Some(end) = response.windows(4).position(|window| window == b"\r\n\r\n")
    {
        response.truncate(end + 4);
    }
    let _ = stream.write_all(&response);
    let _ = stream.flush();
}
