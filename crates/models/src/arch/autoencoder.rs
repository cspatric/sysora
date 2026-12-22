use safetensors::SafeTensors;

use super::precision::Precision;
use super::sequence::check_output;
use crate::{Activation, DenseNetwork, Model, ModelError, WeightsError};

#[derive(Clone, Debug, PartialEq)]
pub struct AutoencoderNetwork {
    network: DenseNetwork,
}

impl AutoencoderNetwork {
    pub fn new(network: DenseNetwork) -> Result<Self, ModelError> {
        if network.input_len() != network.output_len() {
            return Err(ModelError::LayerChain {
                layer: network.layers().len(),
                expected: network.input_len(),
                actual: network.output_len(),
            });
        }
        Ok(Self { network })
    }

    pub fn from_tensors(
        tensors: &SafeTensors<'_>,
        activations: &[Activation],
        precision: Precision,
    ) -> Result<Self, WeightsError> {
        Ok(Self::new(DenseNetwork::from_tensors(tensors, activations, precision)?)?)
    }

    pub fn parameter_count(&self) -> usize {
        self.network.parameter_count()
    }

    pub fn bottleneck(&self) -> usize {
        self.network.layers().iter().map(crate::DenseLayer::outputs).min().unwrap_or(0)
    }
}

impl Model for AutoencoderNetwork {
    fn input_len(&self) -> usize {
        self.network.input_len()
    }

    fn output_len(&self) -> usize {
        1
    }

    fn memory_bytes(&self) -> usize {
        self.network.memory_bytes() + self.network.input_len() * size_of::<f32>()
    }

    #[allow(clippy::cast_precision_loss)]
    fn predict(&self, input: &[f32]) -> Result<Vec<f32>, ModelError> {
        let rebuilt = self.network.predict(input)?;
        let error = input
            .iter()
            .zip(&rebuilt)
            .map(|(original, again)| (original - again) * (original - again))
            .sum::<f32>()
            / input.len() as f32;
        let output = vec![error];
        check_output(&output)?;
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::AutoencoderNetwork;
    use crate::{Activation, DenseLayer, DenseNetwork, Model, ModelError};

    fn offset_network() -> DenseNetwork {
        DenseNetwork::new(vec![
            DenseLayer::new(2, vec![0.0; 4], vec![1.0, 1.0], Activation::Identity).unwrap(),
        ])
        .unwrap()
    }

    #[test]
    fn the_score_is_the_mean_squared_reconstruction_error() {
        let network = AutoencoderNetwork::new(offset_network()).unwrap();
        assert_eq!(network.output_len(), 1);
        assert_eq!(network.predict(&[2.0, 4.0]).unwrap(), [5.0]);
    }

    #[test]
    fn a_perfect_reconstruction_scores_zero() {
        let identity = DenseNetwork::new(vec![
            DenseLayer::new(2, vec![1.0, 0.0, 0.0, 1.0], vec![0.0, 0.0], Activation::Identity)
                .unwrap(),
        ])
        .unwrap();
        let network = AutoencoderNetwork::new(identity).unwrap();
        assert_eq!(network.predict(&[3.0, -1.0]).unwrap(), [0.0]);
    }

    #[test]
    fn a_network_that_changes_the_width_is_not_an_autoencoder() {
        let narrow = DenseNetwork::new(vec![
            DenseLayer::new(2, vec![1.0, 1.0], vec![0.0], Activation::Identity).unwrap(),
        ])
        .unwrap();
        assert!(AutoencoderNetwork::new(narrow).is_err());
    }

    #[test]
    fn inputs_are_checked() {
        let network = AutoencoderNetwork::new(offset_network()).unwrap();
        assert_eq!(
            network.predict(&[1.0]),
            Err(ModelError::InputLength { expected: 2, actual: 1 })
        );
        assert_eq!(network.predict(&[f32::NAN, 1.0]), Err(ModelError::NonFiniteInput { index: 0 }));
        assert_eq!(network.bottleneck(), 2);
    }
}
