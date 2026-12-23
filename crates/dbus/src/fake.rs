use std::io::{self, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::decode::Decoder;
use crate::encode::Encoder;
use crate::error::DbusError;
use crate::message::{
    FIXED_HEADER_BYTES, Frame, Message, MessageKind, encode_error, encode_reply, encode_signal,
};

const MAX_FAKE_MESSAGE_BYTES: usize = 1 << 20;
const ACCEPT_PAUSE: Duration = Duration::from_millis(2);
const SERVER_READ_TIMEOUT: Duration = Duration::from_secs(10);
const SERVER_GUID: &str = "0123456789abcdef0123456789abcdef";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub fn unit_object_path(name: &str) -> String {
    let mut path = String::from("/org/freedesktop/systemd1/unit/");
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() {
            path.push(char::from(byte));
        } else {
            path.push('_');
            path.push(char::from_digit(u32::from(byte >> 4), 16).unwrap_or('0'));
            path.push(char::from_digit(u32::from(byte & 0x0f), 16).unwrap_or('0'));
        }
    }
    path
}

#[derive(Clone, Debug)]
pub struct FakeUnit {
    pub name: String,
    pub load_state: String,
    pub active_state: String,
    pub sub_state: String,
    pub restarts: Option<u32>,
    pub result: String,
    pub active_enter_micros: u64,
}

impl FakeUnit {
    pub fn service(name: &str, active_state: &str, sub_state: &str) -> Self {
        Self {
            name: name.to_owned(),
            load_state: "loaded".to_owned(),
            active_state: active_state.to_owned(),
            sub_state: sub_state.to_owned(),
            restarts: Some(0),
            result: "success".to_owned(),
            active_enter_micros: 0,
        }
    }

    #[must_use]
    pub fn restarts(mut self, restarts: u32) -> Self {
        self.restarts = Some(restarts);
        self
    }

    #[must_use]
    pub fn result(mut self, result: &str) -> Self {
        result.clone_into(&mut self.result);
        self
    }

    #[must_use]
    pub fn entered_at(mut self, micros: u64) -> Self {
        self.active_enter_micros = micros;
        self
    }

    #[must_use]
    pub fn without_service_interface(mut self) -> Self {
        self.restarts = None;
        self
    }
}

#[derive(Debug)]
pub struct Session {
    stream: UnixStream,
    calls: Arc<Mutex<Vec<String>>>,
    serial: u32,
}

impl Session {
    pub fn stream(&mut self) -> &mut UnixStream {
        &mut self.stream
    }

    fn read_byte(&mut self) -> io::Result<u8> {
        let mut byte = [0_u8; 1];
        self.stream.read_exact(&mut byte)?;
        Ok(byte[0])
    }

    fn read_line(&mut self) -> io::Result<String> {
        let mut line = Vec::new();
        loop {
            let byte = self.read_byte()?;
            if byte == b'\n' {
                break;
            }
            line.push(byte);
            if line.len() > 4096 {
                return Err(io::Error::from(io::ErrorKind::InvalidData));
            }
        }
        Ok(String::from_utf8_lossy(&line).trim_end_matches('\r').to_owned())
    }

    pub fn authenticate(&mut self) -> io::Result<()> {
        if self.read_byte()? != 0 {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        let line = self.read_line()?;
        if !line.starts_with("AUTH EXTERNAL ") {
            self.stream.write_all(b"REJECTED EXTERNAL\r\n")?;
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        self.stream.write_all(format!("OK {SERVER_GUID}\r\n").as_bytes())?;
        if self.read_line()? != "BEGIN" {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        Ok(())
    }

    pub fn reject_authentication(&mut self) -> io::Result<()> {
        let _ = self.read_byte()?;
        let _ = self.read_line()?;
        self.stream.write_all(b"REJECTED EXTERNAL\r\n")
    }

    pub fn handshake(&mut self) -> io::Result<()> {
        self.authenticate()?;
        let hello = self.read_call()?;
        let mut body = Encoder::new();
        body.string(":1.7").map_err(io::Error::other)?;
        self.reply(&hello, "s", body.bytes())?;
        let mut acquired = Encoder::new();
        acquired.string(":1.7").map_err(io::Error::other)?;
        let serial = self.next_serial();
        let bytes = encode_signal(
            serial,
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameAcquired",
            "s",
            acquired.bytes(),
        )
        .map_err(io::Error::other)?;
        self.send_raw(&bytes)
    }

    pub fn read_call(&mut self) -> io::Result<Message> {
        let mut first = [0_u8; FIXED_HEADER_BYTES];
        self.stream.read_exact(&mut first)?;
        let frame = Frame::parse(&first, MAX_FAKE_MESSAGE_BYTES).map_err(io::Error::other)?;
        let mut bytes = first.to_vec();
        bytes.resize(frame.total, 0);
        self.stream.read_exact(&mut bytes[FIXED_HEADER_BYTES..])?;
        let message = Message::parse(&frame, &bytes).map_err(io::Error::other)?;
        if message.kind != MessageKind::MethodCall {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        let interface = message.fields.interface.clone().unwrap_or_default();
        let member = message.fields.member.clone().unwrap_or_default();
        lock(&self.calls).push(format!("{interface}.{member}"));
        Ok(message)
    }

    pub fn next_serial(&mut self) -> u32 {
        self.serial += 1;
        self.serial
    }

    pub fn reply(&mut self, call: &Message, signature: &str, body: &[u8]) -> io::Result<()> {
        let serial = self.next_serial();
        let bytes = encode_reply(serial, call.serial, signature, body).map_err(io::Error::other)?;
        self.send_raw(&bytes)
    }

    pub fn error(&mut self, call: &Message, name: &str, text: &str) -> io::Result<()> {
        let serial = self.next_serial();
        let bytes = encode_error(serial, call.serial, name, text).map_err(io::Error::other)?;
        self.send_raw(&bytes)
    }

    pub fn send_raw(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.stream.write_all(bytes)
    }

    pub fn wait_for_close(&mut self) {
        let mut sink = [0_u8; 256];
        while matches!(self.stream.read(&mut sink), Ok(count) if count > 0) {}
    }
}

fn list_units_body(units: &[FakeUnit]) -> Result<Vec<u8>, DbusError> {
    let mut body = Encoder::new();
    let start = body.begin_array(8);
    for unit in units {
        body.align(8);
        for text in [
            unit.name.as_str(),
            "A fake unit",
            unit.load_state.as_str(),
            unit.active_state.as_str(),
            unit.sub_state.as_str(),
            "",
        ] {
            body.string(text)?;
        }
        body.string(&unit_object_path(&unit.name))?;
        body.u32(0);
        body.string("")?;
        body.string("/")?;
    }
    body.end_array(start)?;
    Ok(body.into_bytes())
}

fn property_body(
    unit: &FakeUnit,
    interface: &str,
    property: &str,
) -> Option<Result<Vec<u8>, DbusError>> {
    let mut body = Encoder::new();
    let written = match (interface, property) {
        ("org.freedesktop.systemd1.Service", "NRestarts") => {
            let restarts = unit.restarts?;
            body.variant("u", |inner| {
                inner.u32(restarts);
                Ok(())
            })
        }
        ("org.freedesktop.systemd1.Service", "Result") => {
            unit.restarts?;
            body.variant("s", |inner| inner.string(&unit.result))
        }
        ("org.freedesktop.systemd1.Unit", "ActiveEnterTimestamp") => body.variant("t", |inner| {
            inner.u64(unit.active_enter_micros);
            Ok(())
        }),
        _ => return None,
    };
    Some(written.map(|()| body.into_bytes()))
}

pub type SharedUnits = Arc<Mutex<Vec<FakeUnit>>>;

pub fn shared_units(units: Vec<FakeUnit>) -> SharedUnits {
    Arc::new(Mutex::new(units))
}

pub fn serve_systemd(session: &mut Session, shared: &SharedUnits) -> io::Result<()> {
    serve_systemd_refusing(session, shared, None)
}

pub fn serve_systemd_refusing(
    session: &mut Session,
    shared: &SharedUnits,
    refusal: Option<&str>,
) -> io::Result<()> {
    loop {
        let call = match session.read_call() {
            Ok(call) => call,
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(error) => return Err(error),
        };
        let units = lock(shared).clone();
        let interface = call.fields.interface.clone().unwrap_or_default();
        let member = call.fields.member.clone().unwrap_or_default();
        match (interface.as_str(), member.as_str()) {
            ("org.freedesktop.systemd1.Manager", "ListUnits") => {
                let body = list_units_body(&units).map_err(io::Error::other)?;
                session.reply(&call, "a(ssssssouso)", &body)?;
            }
            ("org.freedesktop.DBus.Properties", "Get") => {
                if let Some(name) = refusal {
                    session.error(&call, name, "refused")?;
                    continue;
                }
                let mut decoder = Decoder::new(&call.body, call.endian);
                let (target, property) = (decoder.string(), decoder.string());
                let (Ok(target), Ok(property)) = (target, property) else {
                    session.error(&call, "org.freedesktop.DBus.Error.InvalidArgs", "arguments")?;
                    continue;
                };
                let path = call.fields.path.clone().unwrap_or_default();
                let Some(unit) = units.iter().find(|unit| unit_object_path(&unit.name) == path)
                else {
                    session.error(&call, "org.freedesktop.DBus.Error.UnknownObject", "no unit")?;
                    continue;
                };
                match property_body(unit, target, property) {
                    Some(body) => session.reply(&call, "v", &body.map_err(io::Error::other)?)?,
                    None => session.error(
                        &call,
                        "org.freedesktop.DBus.Error.UnknownInterface",
                        "no such property",
                    )?,
                }
            }
            _ => session.error(&call, "org.freedesktop.DBus.Error.UnknownMethod", "unknown")?,
        }
    }
}

pub fn list_units_reply(call: &Message, serial: u32) -> io::Result<Vec<u8>> {
    let units: Vec<FakeUnit> = (0..20)
        .map(|index| FakeUnit::service(&format!("unit{index}.service"), "active", "running"))
        .collect();
    let body = list_units_body(&units).map_err(io::Error::other)?;
    encode_reply(serial, call.serial, "a(ssssssouso)", &body).map_err(io::Error::other)
}

pub fn unrelated_signal(serial: u32) -> io::Result<Vec<u8>> {
    let mut body = Encoder::new();
    body.string("noise").map_err(io::Error::other)?;
    encode_signal(serial, "/org/example", "org.example.Noise", "Happened", "s", body.bytes())
        .map_err(io::Error::other)
}

type Handler = dyn Fn(&mut Session) -> io::Result<()> + Send + Sync;

#[derive(Debug)]
pub struct FakeBus {
    path: PathBuf,
    stop: Arc<AtomicBool>,
    calls: Arc<Mutex<Vec<String>>>,
    connections: Arc<AtomicUsize>,
    units: SharedUnits,
    thread: Option<JoinHandle<()>>,
}

impl FakeBus {
    pub fn spawn(
        socket: &Path,
        handler: impl Fn(&mut Session) -> io::Result<()> + Send + Sync + 'static,
    ) -> io::Result<Self> {
        if let Some(parent) = socket.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let listener = UnixListener::bind(socket)?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let connections = Arc::new(AtomicUsize::new(0));
        let handler: Arc<Handler> = Arc::new(handler);
        let thread = {
            let (stop, calls, connections) =
                (Arc::clone(&stop), Arc::clone(&calls), Arc::clone(&connections));
            thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            connections.fetch_add(1, Ordering::Relaxed);
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_read_timeout(Some(SERVER_READ_TIMEOUT));
                            let mut session =
                                Session { stream, calls: Arc::clone(&calls), serial: 0 };
                            let _ = handler(&mut session);
                        }
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(ACCEPT_PAUSE);
                        }
                        Err(_) => break,
                    }
                }
            })
        };
        Ok(Self {
            path: socket.to_owned(),
            stop,
            calls,
            connections,
            units: shared_units(Vec::new()),
            thread: Some(thread),
        })
    }

    pub fn systemd(socket: &Path, units: Vec<FakeUnit>) -> io::Result<Self> {
        let shared = shared_units(units);
        let served = Arc::clone(&shared);
        let mut bus = Self::spawn(socket, move |session| {
            session.handshake()?;
            serve_systemd(session, &served)
        })?;
        bus.units = shared;
        Ok(bus)
    }

    pub fn systemd_refusing_properties(
        socket: &Path,
        units: Vec<FakeUnit>,
        error: &str,
    ) -> io::Result<Self> {
        let shared = shared_units(units);
        let served = Arc::clone(&shared);
        let error = error.to_owned();
        let mut bus = Self::spawn(socket, move |session| {
            session.handshake()?;
            serve_systemd_refusing(session, &served, Some(&error))
        })?;
        bus.units = shared;
        Ok(bus)
    }

    pub fn update_units(&self, change: impl FnOnce(&mut Vec<FakeUnit>)) {
        change(&mut lock(&self.units));
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn calls(&self) -> Vec<String> {
        lock(&self.calls).clone()
    }

    pub fn connections(&self) -> usize {
        self.connections.load(Ordering::Relaxed)
    }
}

impl Drop for FakeBus {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = std::fs::remove_file(&self.path);
    }
}
