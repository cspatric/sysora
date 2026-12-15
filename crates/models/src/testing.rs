use std::borrow::Cow;

use safetensors::tensor::{Dtype, View, serialize};

struct RawTensor {
    shape: Vec<usize>,
    bytes: Vec<u8>,
}

impl View for RawTensor {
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

pub(crate) fn safetensors_bytes(tensors: &[(&str, Vec<usize>, Vec<f32>)]) -> Vec<u8> {
    let entries = tensors.iter().map(|(name, shape, values)| {
        let bytes = values.iter().flat_map(|value| value.to_le_bytes()).collect();
        ((*name).to_owned(), RawTensor { shape: shape.clone(), bytes })
    });
    serialize(entries, None).unwrap()
}

pub(crate) mod pack {
    use std::fmt::Write as _;
    use std::fs;
    use std::path::Path;

    use crate::digest::sha256_hex;

    use super::safetensors_bytes;

    pub(crate) struct Spec<'a> {
        pub id: &'a str,
        pub file: &'a str,
        pub bytes: Vec<u8>,
        pub digest: Option<String>,
        pub architecture: &'a str,
        pub window: usize,
        pub interval_ms: Option<u64>,
    }

    impl<'a> Spec<'a> {
        pub(crate) fn valid(id: &'a str, file: &'a str) -> Self {
            Self {
                id,
                file,
                bytes: demo_weights(4),
                digest: None,
                architecture: "mlp",
                window: 2,
                interval_ms: None,
            }
        }
    }

    pub(crate) fn demo_weights(inputs: usize) -> Vec<u8> {
        let first: Vec<f32> = (0..inputs * 3)
            .map(|index| 0.1 * f32::from(u8::try_from(index % 7).unwrap_or(0)))
            .collect();
        safetensors_bytes(&[
            ("layers.0.weight", vec![3, inputs], first),
            ("layers.0.bias", vec![3], vec![0.0, 0.1, -0.1]),
            ("layers.1.weight", vec![1, 3], vec![0.4, -0.2, 0.7]),
            ("layers.1.bias", vec![1], vec![0.05]),
        ])
    }

    pub(crate) fn write_pack(dir: &Path, schema: u32, specs: &[Spec<'_>]) {
        let mut manifest = format!("schema = {schema}\nname = \"fixture\"\nversion = \"0.0.1\"\n");
        for spec in specs {
            if !spec.file.contains('/') && !spec.file.contains("..") && !spec.file.is_empty() {
                fs::write(dir.join(spec.file), &spec.bytes).unwrap();
            }
            let digest = spec.digest.clone().unwrap_or_else(|| sha256_hex(&spec.bytes));
            write!(
                manifest,
                r#"
[[model]]
id = "{id}"
tier = "nano"
domain = "memory"
file = "{file}"
sha256 = "{digest}"
architecture = "{architecture}"
activations = ["relu", "sigmoid"]
license = "Apache-2.0"
thresholds = {{ warning = 0.6, critical = 0.9 }}

[model.input]
window = {window}
{interval}
[[model.input.features]]
series = "mem.used_percent"
mean = 50.0
std = 20.0

[[model.input.features]]
series = "pressure.some_avg10"
labels = {{ resource = "memory" }}
mean = 1.0
std = 3.0
"#,
                id = spec.id,
                file = spec.file,
                architecture = spec.architecture,
                window = spec.window,
                interval =
                    spec.interval_ms.map_or_else(String::new, |ms| format!("interval_ms = {ms}\n")),
            )
            .unwrap();
        }
        fs::write(dir.join("manifest.toml"), manifest).unwrap();
    }
}
