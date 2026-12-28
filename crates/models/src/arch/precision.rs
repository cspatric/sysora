use safetensors::Dtype;
use safetensors::tensor::TensorView;
use serde::{Deserialize, Serialize};

use crate::WeightsError;
use crate::weights::decode_f32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Precision {
    #[default]
    F32,
    F16,
}

impl Precision {
    pub fn name(self) -> &'static str {
        match self {
            Self::F32 => "f32",
            Self::F16 => "f16",
        }
    }

    pub fn bytes_per_weight(self) -> usize {
        match self {
            Self::F32 => 4,
            Self::F16 => 2,
        }
    }

    fn dtype(self) -> Dtype {
        match self {
            Self::F32 => Dtype::F32,
            Self::F16 => Dtype::F16,
        }
    }
}

pub(crate) fn decode_tensor(
    name: &str,
    view: &TensorView<'_>,
    precision: Precision,
) -> Result<Vec<f32>, WeightsError> {
    if view.dtype() != precision.dtype() {
        return Err(WeightsError::Dtype {
            name: name.to_owned(),
            found: format!("{:?}", view.dtype()),
        });
    }
    Ok(match precision {
        Precision::F32 => decode_f32(view.data()),
        Precision::F16 => decode_f16(view.data()),
    })
}

fn decode_f16(data: &[u8]) -> Vec<f32> {
    let (chunks, _remainder) = data.as_chunks::<2>();
    chunks.iter().map(|chunk| half_to_single(u16::from_le_bytes(*chunk))).collect()
}

fn half_to_single(bits: u16) -> f32 {
    let sign = u32::from(bits >> 15) << 31;
    let exponent = u32::from((bits >> 10) & 0x1f);
    let fraction = u32::from(bits & 0x3ff);
    match exponent {
        0 => {
            let magnitude = f32::from(u16::try_from(fraction).unwrap_or(0)) * SUBNORMAL_STEP;
            if sign == 0 { magnitude } else { -magnitude }
        }
        31 => f32::from_bits(sign | 0x7f80_0000 | (fraction << 13)),
        _ => f32::from_bits(sign | ((exponent + 112) << 23) | (fraction << 13)),
    }
}

const SUBNORMAL_STEP: f32 = 1.0 / 16_777_216.0;

#[cfg(test)]
mod tests {
    use super::{Precision, decode_f16, half_to_single};

    #[test]
    fn converts_representative_half_values_exactly() {
        let cases = [
            (0x0000_u16, 0.0_f32),
            (0x8000, -0.0),
            (0x3c00, 1.0),
            (0xc000, -2.0),
            (0x3800, 0.5),
            (0x7bff, 65_504.0),
            (0x0400, 1.0 / 16_384.0),
            (0x0001, 1.0 / 16_777_216.0),
            (0x03ff, 1_023.0 / 16_777_216.0),
            (0xbc00, -1.0),
            (0x3555, 1_365.0 / 4_096.0),
        ];
        for (bits, expected) in cases {
            assert_eq!(half_to_single(bits), expected, "bits {bits:#06x}");
        }
        assert!(half_to_single(0x8000).is_sign_negative());
    }

    #[test]
    fn infinities_and_nan_stay_non_finite() {
        assert_eq!(half_to_single(0x7c00), f32::INFINITY);
        assert_eq!(half_to_single(0xfc00), f32::NEG_INFINITY);
        assert!(half_to_single(0x7e00).is_nan());
    }

    #[test]
    fn decodes_little_endian_pairs_and_ignores_a_trailing_byte() {
        assert_eq!(decode_f16(&[0x00, 0x3c, 0x00, 0xc0, 0x01]), [1.0, -2.0]);
    }

    #[test]
    fn positive_halves_increase_strictly_with_their_bits() {
        let mut previous = -1.0_f32;
        for bits in 0..0x7c00_u16 {
            let value = half_to_single(bits);
            assert!(value > previous, "bits {bits:#06x}");
            assert_eq!(half_to_single(bits | 0x8000), -value);
            previous = value;
        }
    }

    #[test]
    fn precision_names_and_sizes() {
        assert_eq!(Precision::F32.name(), "f32");
        assert_eq!(Precision::F16.bytes_per_weight(), 2);
        assert_eq!(Precision::default(), Precision::F32);
    }
}
