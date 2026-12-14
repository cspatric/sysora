use std::borrow::Cow;
use std::fs;
use std::path::{Path, PathBuf};

use safetensors::tensor::{Dtype, View, serialize};
use sysora_agent::{Config, ModelsConfig};
use sysora_host::HostPaths;
use sysora_models::sha256_hex;
use sysora_prompt::testing::ScriptedTerminal;
use sysora_telemetry::Timestamp;

use crate::init::Session;
use crate::locations::Locations;

pub(crate) struct Host {
    dir: tempfile::TempDir,
}

impl Host {
    pub(crate) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("proc")).unwrap();
        fs::write(
            dir.path().join("proc/meminfo"),
            "MemTotal: 1000 kB\nMemAvailable: 500 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n",
        )
        .unwrap();
        Self { dir }
    }

    pub(crate) fn path(&self) -> &Path {
        self.dir.path()
    }

    pub(crate) fn home(&self) -> PathBuf {
        self.path().join("home")
    }

    pub(crate) fn session(&self) -> Session {
        let home = self.home();
        let defaults = Config::default();
        Session {
            locations: Locations::from_lookup(
                move |name| (name == "HOME").then(|| home.clone()),
                false,
            ),
            paths: HostPaths::under(self.path()),
            models: ModelsConfig { dir: self.path().join("models"), ..defaults.models },
            socket: self.path().join("docker.sock"),
            output: Some(self.path().join("out/sysora.toml")),
            force: false,
            dry_run: false,
            now: Timestamp::from_unix_millis(1_797_267_000_000),
        }
    }
}

pub(crate) fn shown(terminal: &ScriptedTerminal, text: &str) -> bool {
    terminal.screen().text().contains(text)
}

pub(crate) fn seen(terminal: &ScriptedTerminal, text: &str) -> bool {
    shown(terminal, text) || terminal.frames().iter().flatten().any(|line| line.contains(text))
}

struct Tensor {
    shape: Vec<usize>,
    bytes: Vec<u8>,
}

impl View for Tensor {
    fn dtype(&self) -> Dtype {
        Dtype::F32
    }

    fn shape(&self) -> &[usize] {
        &self.shape
    }

    fn data(&self) -> Cow<'_, [u8]> {
        Cow::Borrowed(&self.bytes)
    }

    fn data_len(&self) -> usize {
        self.bytes.len()
    }
}

fn weights() -> Vec<u8> {
    let tensor = |shape: Vec<usize>, values: &[f32]| Tensor {
        shape,
        bytes: values.iter().flat_map(|value| value.to_le_bytes()).collect(),
    };
    serialize(
        [
            ("layers.0.weight".to_owned(), tensor(vec![1, 2], &[0.0, 1.0])),
            ("layers.0.bias".to_owned(), tensor(vec![1], &[0.0])),
        ],
        None,
    )
    .unwrap()
}

pub(crate) fn write_pack(dir: &Path, tamper: bool) {
    let bytes = weights();
    let digest = sha256_hex(&bytes);
    let stored = if tamper {
        let mut altered = bytes;
        let last = altered.len() - 1;
        altered[last] ^= 0xff;
        altered
    } else {
        bytes
    };
    fs::write(dir.join("nano-memory.safetensors"), stored).unwrap();
    fs::write(
        dir.join("manifest.toml"),
        format!(
            r#"schema = 1
name = "test-pack"
version = "0.0.1"

[[model]]
id = "nano-memory"
tier = "nano"
domain = "memory"
file = "nano-memory.safetensors"
sha256 = "{digest}"
architecture = "mlp"
activations = ["sigmoid"]
license = "Apache-2.0"
thresholds = {{ warning = 0.7, critical = 0.9 }}

[model.input]
window = 2

[[model.input.features]]
series = "mem.used_percent"
mean = 50.0
std = 10.0
"#
        ),
    )
    .unwrap();
}
