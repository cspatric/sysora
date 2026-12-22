use std::borrow::Cow;
use std::fs;
use std::path::Path;

use safetensors::tensor::{Dtype, View, serialize};
use sysora_models::sha256_hex;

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

pub fn write_pack(dir: &Path, tamper: bool) {
    write_pack_for(dir, "nano-memory", tamper, None, 0.7);
}

pub fn write_paced_pack(dir: &Path, interval_ms: u64) {
    write_pack_for(dir, "nano-memory", false, Some(interval_ms), 0.7);
}

pub fn write_pack_variant(dir: &Path, id: &str, warning: f64, tamper: bool) {
    write_pack_for(dir, id, tamper, None, warning);
}

fn write_pack_for(dir: &Path, id: &str, tamper: bool, interval_ms: Option<u64>, warning: f64) {
    let interval = interval_ms.map_or_else(String::new, |ms| format!("interval_ms = {ms}\n"));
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
    fs::write(dir.join(format!("{id}.safetensors")), stored).unwrap();
    fs::write(
        dir.join("manifest.toml"),
        format!(
            r#"schema = 1
name = "test-pack"
version = "0.0.1"

[[model]]
id = "{id}"
tier = "nano"
domain = "memory"
file = "{id}.safetensors"
sha256 = "{digest}"
architecture = "mlp"
activations = ["sigmoid"]
license = "Apache-2.0"
thresholds = {{ warning = {warning}, critical = 0.9 }}

[model.input]
window = 2
{interval}
[[model.input.features]]
series = "mem.used_percent"
mean = 50.0
std = 10.0
"#
        ),
    )
    .unwrap();
}

pub fn write_v2_pack(dir: &Path, mode: &str) {
    let bytes = weights();
    let digest = sha256_hex(&bytes);
    fs::write(dir.join("nano-memory.safetensors"), bytes).unwrap();
    fs::write(
        dir.join("manifest.toml"),
        format!(
            r#"schema = 2
name = "test-pack-v2"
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
mode = "{mode}"
version = "3"

[model.input]
spec = "sysora.features"
spec_version = 1

[[model.input.features]]
kind = "window"
series = "mem.used_percent"
window = 2
mean = 50.0
std = 10.0

[[model.outputs]]
name = "score"
thresholds = {{ warning = 0.7, critical = 0.9 }}
calibration = {{ kind = "identity" }}
"#
        ),
    )
    .unwrap();
}
