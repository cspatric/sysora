use std::fmt::Debug;

use crate::ModelError;

pub trait Model: Debug + Send + Sync {
    fn input_len(&self) -> usize;

    fn output_len(&self) -> usize;

    fn memory_bytes(&self) -> usize;

    fn predict(&self, input: &[f32]) -> Result<Vec<f32>, ModelError>;
}
