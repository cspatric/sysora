use std::mem::size_of;

use safetensors::SafeTensors;

use super::precision::{Precision, decode_tensor};
use super::sequence::{check_input, check_output};
use crate::weights::expect_shape;
use crate::{Activation, DenseNetwork, LayerProblem, Model, ModelError, WeightsError};

pub const MAX_TCN_LAYERS: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct ConvLayer {
    inputs: usize,
    outputs: usize,
    width: usize,
    dilation: usize,
    weights: Vec<f32>,
    bias: Vec<f32>,
}

impl ConvLayer {
    pub fn new(
        inputs: usize,
        width: usize,
        dilation: usize,
        weights: Vec<f32>,
        bias: Vec<f32>,
    ) -> Result<Self, LayerProblem> {
        let outputs = bias.len();
        if inputs == 0 || outputs == 0 || width == 0 || dilation == 0 {
            return Err(LayerProblem::Empty);
        }
        let expected = outputs.saturating_mul(inputs).saturating_mul(width);
        if weights.len() != expected {
            return Err(LayerProblem::WeightCount { expected, actual: weights.len() });
        }
        if !weights.iter().chain(&bias).all(|value| value.is_finite()) {
            return Err(LayerProblem::NonFinite);
        }
        Ok(Self { inputs, outputs, width, dilation, weights, bias })
    }

    pub fn parameter_count(&self) -> usize {
        self.weights.len() + self.bias.len()
    }

    fn forward(&self, input: &[f32], steps: usize, output: &mut [f32]) {
        for out in 0..self.outputs {
            for step in 0..steps {
                let mut sum = self.bias[out];
                for tap in 0..self.width {
                    let back = (self.width - 1 - tap) * self.dilation;
                    let Some(source) = step.checked_sub(back) else { continue };
                    for channel in 0..self.inputs {
                        let weight = self.weights[(out * self.inputs + channel) * self.width + tap];
                        sum += weight * input[channel * steps + source];
                    }
                }
                output[out * steps + step] = sum.max(0.0);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TcnNetwork {
    steps: usize,
    layers: Vec<ConvLayer>,
    head: DenseNetwork,
}

impl TcnNetwork {
    pub fn new(
        steps: usize,
        layers: Vec<ConvLayer>,
        head: DenseNetwork,
    ) -> Result<Self, ModelError> {
        if steps == 0 || layers.is_empty() {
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
        let last = layers.last().map_or(0, |layer| layer.outputs);
        if head.input_len() != last {
            return Err(ModelError::LayerChain {
                layer: layers.len(),
                expected: head.input_len(),
                actual: last,
            });
        }
        Ok(Self { steps, layers, head })
    }

    pub fn from_tensors(
        tensors: &SafeTensors<'_>,
        activations: &[Activation],
        precision: Precision,
        input_len: usize,
    ) -> Result<Self, WeightsError> {
        let mut layers = Vec::new();
        let mut channels = 0;
        for index in 0..MAX_TCN_LAYERS {
            let weight_name = format!("tcn.{index}.weight");
            let Ok(weight) = tensors.tensor(&weight_name) else { break };
            let bias_name = format!("tcn.{index}.bias");
            let bias = tensors
                .tensor(&bias_name)
                .map_err(|_| WeightsError::MissingTensor { name: bias_name.clone() })?;
            let &[outputs, inputs, width] = weight.shape() else {
                return Err(WeightsError::NotMatrix {
                    name: weight_name,
                    found: weight.shape().to_vec(),
                });
            };
            expect_shape(&bias_name, bias.shape(), &[outputs])?;
            if index == 0 {
                channels = inputs;
            }
            let dilation = 1_usize << index;
            let layer = ConvLayer::new(
                inputs,
                width,
                dilation,
                decode_tensor(&weight_name, &weight, precision)?,
                decode_tensor(&bias_name, &bias, precision)?,
            )
            .map_err(|problem| ModelError::Layer { layer: index, problem })?;
            layers.push(layer);
        }
        if layers.is_empty() {
            return Err(WeightsError::MissingTensor { name: "tcn.0.weight".to_owned() });
        }
        let extra = format!("tcn.{MAX_TCN_LAYERS}.weight");
        if tensors.tensor(&extra).is_ok() {
            return Err(WeightsError::UnexpectedLayer {
                index: MAX_TCN_LAYERS,
                activations: MAX_TCN_LAYERS,
            });
        }
        if channels == 0 || input_len / channels * channels != input_len {
            return Err(WeightsError::Shape {
                name: "tcn.0.weight".to_owned(),
                expected: vec![0, channels.max(1), 0],
                found: vec![input_len],
            });
        }
        let head = DenseNetwork::from_tensors(tensors, activations, precision)?;
        Ok(Self::new(input_len / channels, layers, head)?)
    }

    pub fn channels(&self) -> usize {
        self.layers.first().map_or(0, |layer| layer.inputs)
    }

    pub fn steps(&self) -> usize {
        self.steps
    }

    pub fn parameter_count(&self) -> usize {
        self.layers.iter().map(ConvLayer::parameter_count).sum::<usize>()
            + self.head.parameter_count()
    }

    fn widest(&self) -> usize {
        self.layers.iter().map(|layer| layer.outputs).max().unwrap_or(0).max(self.channels())
    }
}

impl Model for TcnNetwork {
    fn input_len(&self) -> usize {
        self.channels() * self.steps
    }

    fn output_len(&self) -> usize {
        self.head.output_len()
    }

    fn memory_bytes(&self) -> usize {
        size_of::<Self>()
            + self.layers.len() * size_of::<ConvLayer>()
            + (self.parameter_count() - self.head.parameter_count()) * size_of::<f32>()
            + self.head.memory_bytes()
            + 2 * self.widest() * self.steps * size_of::<f32>()
    }

    fn predict(&self, input: &[f32]) -> Result<Vec<f32>, ModelError> {
        check_input(self.input_len(), input)?;
        let mut current = input.to_vec();
        for layer in &self.layers {
            let mut next = vec![0.0_f32; layer.outputs * self.steps];
            layer.forward(&current, self.steps, &mut next);
            current = next;
        }
        let outputs = self.layers.last().map_or(0, |layer| layer.outputs);
        let last: Vec<f32> =
            (0..outputs).map(|channel| current[channel * self.steps + self.steps - 1]).collect();
        let output = self.head.predict(&last)?;
        check_output(&output)?;
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::{ConvLayer, TcnNetwork};
    use crate::{Activation, DenseLayer, DenseNetwork, Model, ModelError};

    fn head() -> DenseNetwork {
        DenseNetwork::new(vec![
            DenseLayer::new(1, vec![1.0], vec![0.0], Activation::Identity).unwrap(),
        ])
        .unwrap()
    }

    fn one_tap_pair() -> ConvLayer {
        ConvLayer::new(1, 2, 1, vec![1.0, 2.0], vec![0.0]).unwrap()
    }

    #[test]
    fn is_causal_and_zero_padded() {
        let network = TcnNetwork::new(3, vec![one_tap_pair()], head()).unwrap();
        assert_eq!(network.predict(&[1.0, 2.0, 3.0]).unwrap(), [8.0]);
        assert_eq!(network.predict(&[5.0, 2.0, 3.0]).unwrap(), [8.0]);
        assert_eq!(network.predict(&[1.0, 2.0, 9.0]).unwrap(), [20.0]);
    }

    #[test]
    fn the_first_step_sees_only_zero_padding_before_it() {
        let network = TcnNetwork::new(1, vec![one_tap_pair()], head()).unwrap();
        assert_eq!(network.predict(&[4.0]).unwrap(), [8.0]);
    }

    #[test]
    fn dilation_reaches_further_back() {
        let first = ConvLayer::new(1, 2, 1, vec![0.0, 1.0], vec![0.0]).unwrap();
        let second = ConvLayer::new(1, 2, 2, vec![1.0, 0.0], vec![0.0]).unwrap();
        let network = TcnNetwork::new(4, vec![first, second], head()).unwrap();
        assert_eq!(network.predict(&[1.0, 2.0, 3.0, 4.0]).unwrap(), [2.0]);
    }

    #[test]
    fn relu_clips_negative_activations() {
        let layer = ConvLayer::new(1, 1, 1, vec![1.0], vec![-5.0]).unwrap();
        let network = TcnNetwork::new(2, vec![layer], head()).unwrap();
        assert_eq!(network.predict(&[1.0, 9.0]).unwrap(), [4.0]);
        assert_eq!(network.predict(&[1.0, 2.0]).unwrap(), [0.0]);
    }

    #[test]
    fn rejects_inconsistent_shapes_and_bad_inputs() {
        assert!(ConvLayer::new(1, 2, 1, vec![1.0], vec![0.0]).is_err());
        assert!(ConvLayer::new(1, 2, 0, vec![1.0, 1.0], vec![0.0]).is_err());
        assert!(ConvLayer::new(1, 1, 1, vec![f32::INFINITY], vec![0.0]).is_err());
        assert_eq!(TcnNetwork::new(3, Vec::new(), head()).unwrap_err(), ModelError::EmptyNetwork);
        assert_eq!(
            TcnNetwork::new(0, vec![one_tap_pair()], head()).unwrap_err(),
            ModelError::EmptyNetwork
        );
        let wide = ConvLayer::new(1, 1, 1, vec![1.0, 1.0], vec![0.0, 0.0]).unwrap();
        assert!(TcnNetwork::new(3, vec![wide], head()).is_err());
        let mismatched = ConvLayer::new(2, 1, 1, vec![1.0, 1.0], vec![0.0]).unwrap();
        assert!(TcnNetwork::new(3, vec![one_tap_pair(), mismatched.clone()], head()).is_err());
        let network = TcnNetwork::new(3, vec![one_tap_pair()], head()).unwrap();
        assert_eq!(
            network.predict(&[1.0]),
            Err(ModelError::InputLength { expected: 3, actual: 1 })
        );
        assert_eq!(
            network.predict(&[1.0, f32::INFINITY, 1.0]),
            Err(ModelError::NonFiniteInput { index: 1 })
        );
    }

    #[test]
    fn reports_its_size() {
        let network = TcnNetwork::new(3, vec![one_tap_pair()], head()).unwrap();
        assert_eq!(network.input_len(), 3);
        assert_eq!(network.channels(), 1);
        assert_eq!(network.parameter_count(), 3 + 2);
        assert!(network.memory_bytes() > network.parameter_count() * 4);
    }
}
