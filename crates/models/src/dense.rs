use std::mem::size_of;

use safetensors::SafeTensors;

use crate::arch::{Precision, decode_tensor};
use crate::weights::expect_shape;
use crate::{Activation, LayerProblem, Model, ModelError, WeightsError};

#[derive(Clone, Debug, PartialEq)]
pub struct DenseLayer {
    inputs: usize,
    outputs: usize,
    weights: Vec<f32>,
    bias: Vec<f32>,
    activation: Activation,
}

impl DenseLayer {
    pub fn new(
        inputs: usize,
        weights: Vec<f32>,
        bias: Vec<f32>,
        activation: Activation,
    ) -> Result<Self, LayerProblem> {
        let outputs = bias.len();
        if inputs == 0 || outputs == 0 {
            return Err(LayerProblem::Empty);
        }
        let expected = inputs.saturating_mul(outputs);
        if weights.len() != expected {
            return Err(LayerProblem::WeightCount { expected, actual: weights.len() });
        }
        if !weights.iter().chain(&bias).all(|value| value.is_finite()) {
            return Err(LayerProblem::NonFinite);
        }
        Ok(Self { inputs, outputs, weights, bias, activation })
    }

    pub fn inputs(&self) -> usize {
        self.inputs
    }

    pub fn outputs(&self) -> usize {
        self.outputs
    }

    pub fn activation(&self) -> Activation {
        self.activation
    }

    pub fn parameter_count(&self) -> usize {
        self.weights.len() + self.bias.len()
    }

    fn forward(&self, input: &[f32]) -> Vec<f32> {
        self.weights
            .chunks_exact(self.inputs)
            .zip(&self.bias)
            .map(|(row, bias)| {
                let sum: f32 = row.iter().zip(input).map(|(weight, value)| weight * value).sum();
                self.activation.apply(sum + bias)
            })
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DenseNetwork {
    layers: Vec<DenseLayer>,
}

impl DenseNetwork {
    pub fn new(layers: Vec<DenseLayer>) -> Result<Self, ModelError> {
        if layers.is_empty() {
            return Err(ModelError::EmptyNetwork);
        }
        for (index, pair) in layers.windows(2).enumerate() {
            if let [previous, next] = pair
                && previous.outputs != next.inputs
            {
                return Err(ModelError::LayerChain {
                    layer: index + 1,
                    expected: next.inputs,
                    actual: previous.outputs,
                });
            }
        }
        Ok(Self { layers })
    }

    pub fn from_safetensors(
        bytes: &[u8],
        activations: &[Activation],
    ) -> Result<Self, WeightsError> {
        if activations.is_empty() {
            return Err(WeightsError::NoActivations);
        }
        let tensors = SafeTensors::deserialize(bytes)?;
        Self::from_tensors(&tensors, activations, Precision::F32)
    }

    pub fn from_tensors(
        tensors: &SafeTensors<'_>,
        activations: &[Activation],
        precision: Precision,
    ) -> Result<Self, WeightsError> {
        if activations.is_empty() {
            return Err(WeightsError::NoActivations);
        }
        let mut layers = Vec::with_capacity(activations.len());
        for (index, activation) in activations.iter().enumerate() {
            let weight_name = format!("layers.{index}.weight");
            let bias_name = format!("layers.{index}.bias");
            let weight = tensors
                .tensor(&weight_name)
                .map_err(|_| WeightsError::MissingTensor { name: weight_name.clone() })?;
            let bias = tensors
                .tensor(&bias_name)
                .map_err(|_| WeightsError::MissingTensor { name: bias_name.clone() })?;
            let &[outputs, inputs] = weight.shape() else {
                return Err(WeightsError::NotMatrix {
                    name: weight_name,
                    found: weight.shape().to_vec(),
                });
            };
            expect_shape(&bias_name, bias.shape(), &[outputs])?;
            let layer = DenseLayer::new(
                inputs,
                decode_tensor(&weight_name, &weight, precision)?,
                decode_tensor(&bias_name, &bias, precision)?,
                *activation,
            )
            .map_err(|problem| ModelError::Layer { layer: index, problem })?;
            layers.push(layer);
        }
        let extra = format!("layers.{}.weight", activations.len());
        if tensors.tensor(&extra).is_ok() {
            return Err(WeightsError::UnexpectedLayer {
                index: activations.len(),
                activations: activations.len(),
            });
        }
        Ok(Self::new(layers)?)
    }

    pub fn layers(&self) -> &[DenseLayer] {
        &self.layers
    }

    pub fn parameter_count(&self) -> usize {
        self.layers.iter().map(DenseLayer::parameter_count).sum()
    }
}

impl Model for DenseNetwork {
    fn input_len(&self) -> usize {
        self.layers.first().map_or(0, DenseLayer::inputs)
    }

    fn output_len(&self) -> usize {
        self.layers.last().map_or(0, DenseLayer::outputs)
    }

    fn memory_bytes(&self) -> usize {
        size_of::<Self>()
            + self.layers.len() * size_of::<DenseLayer>()
            + self.parameter_count() * size_of::<f32>()
    }

    fn predict(&self, input: &[f32]) -> Result<Vec<f32>, ModelError> {
        if input.len() != self.input_len() {
            return Err(ModelError::InputLength {
                expected: self.input_len(),
                actual: input.len(),
            });
        }
        if let Some(index) = input.iter().position(|value| !value.is_finite()) {
            return Err(ModelError::NonFiniteInput { index });
        }
        let mut activations = input.to_vec();
        for layer in &self.layers {
            activations = layer.forward(&activations);
        }
        if activations.iter().any(|value| !value.is_finite()) {
            return Err(ModelError::NonFiniteOutput);
        }
        Ok(activations)
    }
}

#[cfg(test)]
mod tests {
    use super::{DenseLayer, DenseNetwork};
    use crate::testing::safetensors_bytes;
    use crate::{Activation, LayerProblem, Model, ModelError, WeightsError};

    fn two_layer_network() -> DenseNetwork {
        let hidden = DenseLayer::new(
            2,
            vec![1.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            vec![0.0, 0.0, -1.0],
            Activation::Relu,
        )
        .unwrap();
        let output =
            DenseLayer::new(3, vec![0.5, 0.5, 1.0], vec![0.25], Activation::Identity).unwrap();
        DenseNetwork::new(vec![hidden, output]).unwrap()
    }

    #[test]
    fn predicts_with_hand_computed_values() {
        let network = two_layer_network();
        let output = network.predict(&[2.0, 4.0]).unwrap();
        assert_eq!(output.len(), 1);
        assert!((output[0] - (0.5 * 2.0 + 0.5 * 4.0 + 5.0 + 0.25)).abs() < 1e-6);
    }

    #[test]
    fn reports_its_shape_and_size() {
        let network = two_layer_network();
        assert_eq!(network.input_len(), 2);
        assert_eq!(network.output_len(), 1);
        assert_eq!(network.parameter_count(), 6 + 3 + 3 + 1);
        assert!(network.memory_bytes() > network.parameter_count() * 4);
    }

    #[test]
    fn rejects_inputs_of_the_wrong_length() {
        let error = two_layer_network().predict(&[1.0]).unwrap_err();
        assert_eq!(error, ModelError::InputLength { expected: 2, actual: 1 });
    }

    #[test]
    fn rejects_non_finite_inputs() {
        let error = two_layer_network().predict(&[1.0, f32::NAN]).unwrap_err();
        assert_eq!(error, ModelError::NonFiniteInput { index: 1 });
    }

    #[test]
    fn detects_overflowing_outputs() {
        let layer = DenseLayer::new(1, vec![f32::MAX], vec![0.0], Activation::Identity).unwrap();
        let chained = DenseLayer::new(1, vec![f32::MAX], vec![0.0], Activation::Identity).unwrap();
        let network = DenseNetwork::new(vec![layer, chained]).unwrap();
        assert_eq!(network.predict(&[10.0]).unwrap_err(), ModelError::NonFiniteOutput);
    }

    #[test]
    fn rejects_malformed_layers() {
        assert_eq!(
            DenseLayer::new(2, vec![1.0], vec![0.0], Activation::Relu).unwrap_err(),
            LayerProblem::WeightCount { expected: 2, actual: 1 }
        );
        assert_eq!(
            DenseLayer::new(0, vec![], vec![0.0], Activation::Relu).unwrap_err(),
            LayerProblem::Empty
        );
        assert_eq!(
            DenseLayer::new(1, vec![f32::INFINITY], vec![0.0], Activation::Relu).unwrap_err(),
            LayerProblem::NonFinite
        );
    }

    #[test]
    fn rejects_networks_whose_layers_do_not_chain() {
        let first = DenseLayer::new(2, vec![1.0, 1.0], vec![0.0], Activation::Relu).unwrap();
        let second = DenseLayer::new(3, vec![1.0; 3], vec![0.0], Activation::Relu).unwrap();
        assert_eq!(
            DenseNetwork::new(vec![first, second]).unwrap_err(),
            ModelError::LayerChain { layer: 1, expected: 3, actual: 1 }
        );
        assert_eq!(DenseNetwork::new(vec![]).unwrap_err(), ModelError::EmptyNetwork);
    }

    #[test]
    fn loads_the_same_network_from_safetensors() {
        let bytes = safetensors_bytes(&[
            ("layers.0.weight", vec![3, 2], vec![1.0, 0.0, 0.0, 1.0, 1.0, 1.0]),
            ("layers.0.bias", vec![3], vec![0.0, 0.0, -1.0]),
            ("layers.1.weight", vec![1, 3], vec![0.5, 0.5, 1.0]),
            ("layers.1.bias", vec![1], vec![0.25]),
        ]);
        let loaded =
            DenseNetwork::from_safetensors(&bytes, &[Activation::Relu, Activation::Identity])
                .unwrap();
        assert_eq!(loaded, two_layer_network());
    }

    #[test]
    fn safetensors_loading_reports_missing_tensors() {
        let bytes = safetensors_bytes(&[("layers.0.weight", vec![1, 1], vec![1.0])]);
        let error = DenseNetwork::from_safetensors(&bytes, &[Activation::Relu]).unwrap_err();
        assert!(
            matches!(error, WeightsError::MissingTensor { ref name } if name == "layers.0.bias")
        );
    }

    #[test]
    fn safetensors_loading_reports_bad_shapes() {
        let bytes = safetensors_bytes(&[
            ("layers.0.weight", vec![2, 2], vec![1.0; 4]),
            ("layers.0.bias", vec![3], vec![0.0; 3]),
        ]);
        let error = DenseNetwork::from_safetensors(&bytes, &[Activation::Relu]).unwrap_err();
        assert!(matches!(error, WeightsError::Shape { .. }));
    }

    #[test]
    fn safetensors_loading_says_that_a_weight_must_be_a_matrix() {
        let bytes = safetensors_bytes(&[
            ("layers.0.weight", vec![4], vec![1.0; 4]),
            ("layers.0.bias", vec![4], vec![0.0; 4]),
        ]);
        let error = DenseNetwork::from_safetensors(&bytes, &[Activation::Relu]).unwrap_err();
        assert!(
            matches!(error, WeightsError::NotMatrix { ref found, .. } if found.as_slice() == [4])
        );
        assert!(error.to_string().contains("[outputs, inputs]"));
    }

    #[test]
    fn safetensors_loading_rejects_more_layers_than_activations() {
        let bytes = safetensors_bytes(&[
            ("layers.0.weight", vec![1, 1], vec![1.0]),
            ("layers.0.bias", vec![1], vec![0.0]),
            ("layers.1.weight", vec![1, 1], vec![1.0]),
            ("layers.1.bias", vec![1], vec![0.0]),
        ]);
        let error = DenseNetwork::from_safetensors(&bytes, &[Activation::Relu]).unwrap_err();
        assert!(matches!(error, WeightsError::UnexpectedLayer { index: 1, .. }));
    }

    #[test]
    fn safetensors_loading_rejects_garbage_and_empty_activation_lists() {
        assert!(matches!(
            DenseNetwork::from_safetensors(b"not a model", &[Activation::Relu]).unwrap_err(),
            WeightsError::Format(_)
        ));
        assert!(matches!(
            DenseNetwork::from_safetensors(b"", &[]).unwrap_err(),
            WeightsError::NoActivations
        ));
    }
}
