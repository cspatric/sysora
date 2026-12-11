use crate::WeightsError;

pub(crate) fn decode_f32(data: &[u8]) -> Vec<f32> {
    let (chunks, _remainder) = data.as_chunks::<4>();
    chunks.iter().map(|chunk| f32::from_le_bytes(*chunk)).collect()
}

pub(crate) fn expect_shape(
    name: &str,
    found: &[usize],
    expected: &[usize],
) -> Result<(), WeightsError> {
    if found == expected {
        return Ok(());
    }
    Err(WeightsError::Shape {
        name: name.to_owned(),
        expected: expected.to_vec(),
        found: found.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::{decode_f32, expect_shape};

    #[test]
    fn decodes_little_endian_floats() {
        let mut bytes = Vec::new();
        bytes.extend(1.5_f32.to_le_bytes());
        bytes.extend((-2.0_f32).to_le_bytes());
        assert_eq!(decode_f32(&bytes), [1.5, -2.0]);
    }

    #[test]
    fn ignores_a_trailing_partial_value() {
        assert_eq!(decode_f32(&[0, 0, 128, 63, 1, 2]), [1.0]);
    }

    #[test]
    fn matching_shapes_pass_and_others_fail() {
        assert!(expect_shape("bias", &[3], &[3]).is_ok());
        assert!(expect_shape("bias", &[2], &[3]).is_err());
    }
}
