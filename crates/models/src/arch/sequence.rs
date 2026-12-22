use crate::ModelError;

pub(crate) fn check_input(expected: usize, input: &[f32]) -> Result<(), ModelError> {
    if input.len() != expected {
        return Err(ModelError::InputLength { expected, actual: input.len() });
    }
    if let Some(index) = input.iter().position(|value| !value.is_finite()) {
        return Err(ModelError::NonFiniteInput { index });
    }
    Ok(())
}

pub(crate) fn check_output(output: &[f32]) -> Result<(), ModelError> {
    if output.iter().any(|value| !value.is_finite()) {
        return Err(ModelError::NonFiniteOutput);
    }
    Ok(())
}
