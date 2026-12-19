use std::mem::size_of;

use safetensors::SafeTensors;

use super::precision::{Precision, decode_tensor};
use super::sequence::{check_input, check_output};
use crate::weights::expect_shape;
use crate::{Activation, DenseNetwork, LayerProblem, Model, ModelError, WeightsError};

const GATES: usize = 3;

#[derive(Clone, Debug, PartialEq)]
pub struct GruNetwork {
    channels: usize,
    steps: usize,
    hidden: usize,
    input_weights: Vec<f32>,
    hidden_weights: Vec<f32>,
    input_bias: Vec<f32>,
    hidden_bias: Vec<f32>,
    head: DenseNetwork,
}

impl GruNetwork {
    pub fn new(
        channels: usize,
        steps: usize,
        hidden: usize,
        weights: GruWeights,
        head: DenseNetwork,
    ) -> Result<Self, ModelError> {
        if channels == 0 || steps == 0 || hidden == 0 {
            return Err(ModelError::Layer { layer: 0, problem: LayerProblem::Empty });
        }
        let gate_rows = hidden * GATES;
        for (expected, actual) in [
            (gate_rows * channels, weights.input_weights.len()),
            (gate_rows * hidden, weights.hidden_weights.len()),
        ] {
            if expected != actual {
                return Err(ModelError::Layer {
                    layer: 0,
                    problem: LayerProblem::WeightCount { expected, actual },
                });
            }
        }
        for actual in [weights.input_bias.len(), weights.hidden_bias.len()] {
            if actual != gate_rows {
                return Err(ModelError::Layer {
                    layer: 0,
                    problem: LayerProblem::BiasCount { expected: gate_rows, actual },
                });
            }
        }
        let finite = [
            &weights.input_weights,
            &weights.hidden_weights,
            &weights.input_bias,
            &weights.hidden_bias,
        ]
        .iter()
        .all(|values| values.iter().all(|value| value.is_finite()));
        if !finite {
            return Err(ModelError::Layer { layer: 0, problem: LayerProblem::NonFinite });
        }
        if head.input_len() != hidden {
            return Err(ModelError::LayerChain {
                layer: 1,
                expected: head.input_len(),
                actual: hidden,
            });
        }
        Ok(Self {
            channels,
            steps,
            hidden,
            input_weights: weights.input_weights,
            hidden_weights: weights.hidden_weights,
            input_bias: weights.input_bias,
            hidden_bias: weights.hidden_bias,
            head,
        })
    }

    pub fn from_tensors(
        tensors: &SafeTensors<'_>,
        activations: &[Activation],
        precision: Precision,
        input_len: usize,
    ) -> Result<Self, WeightsError> {
        let view = |name: &str| {
            tensors.tensor(name).map_err(|_| WeightsError::MissingTensor { name: name.to_owned() })
        };
        let input_view = view("gru.weight_ih")?;
        let &[rows, channels] = input_view.shape() else {
            return Err(WeightsError::NotMatrix {
                name: "gru.weight_ih".to_owned(),
                found: input_view.shape().to_vec(),
            });
        };
        if rows == 0
            || rows / GATES * GATES != rows
            || channels == 0
            || input_len / channels * channels != input_len
        {
            return Err(WeightsError::Shape {
                name: "gru.weight_ih".to_owned(),
                expected: vec![GATES * (rows / GATES).max(1), channels.max(1)],
                found: vec![rows, channels],
            });
        }
        let hidden = rows / GATES;
        let hidden_view = view("gru.weight_hh")?;
        expect_shape("gru.weight_hh", hidden_view.shape(), &[rows, hidden])?;
        let input_bias = view("gru.bias_ih")?;
        expect_shape("gru.bias_ih", input_bias.shape(), &[rows])?;
        let hidden_bias = view("gru.bias_hh")?;
        expect_shape("gru.bias_hh", hidden_bias.shape(), &[rows])?;
        let weights = GruWeights {
            input_weights: decode_tensor("gru.weight_ih", &input_view, precision)?,
            hidden_weights: decode_tensor("gru.weight_hh", &hidden_view, precision)?,
            input_bias: decode_tensor("gru.bias_ih", &input_bias, precision)?,
            hidden_bias: decode_tensor("gru.bias_hh", &hidden_bias, precision)?,
        };
        let head = DenseNetwork::from_tensors(tensors, activations, precision)?;
        Ok(Self::new(channels, input_len / channels, hidden, weights, head)?)
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn steps(&self) -> usize {
        self.steps
    }

    pub fn hidden(&self) -> usize {
        self.hidden
    }

    pub fn parameter_count(&self) -> usize {
        self.input_weights.len()
            + self.hidden_weights.len()
            + self.input_bias.len()
            + self.hidden_bias.len()
            + self.head.parameter_count()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GruWeights {
    pub input_weights: Vec<f32>,
    pub hidden_weights: Vec<f32>,
    pub input_bias: Vec<f32>,
    pub hidden_bias: Vec<f32>,
}

impl Model for GruNetwork {
    fn input_len(&self) -> usize {
        self.channels * self.steps
    }

    fn output_len(&self) -> usize {
        self.head.output_len()
    }

    fn memory_bytes(&self) -> usize {
        size_of::<Self>()
            + (self.parameter_count() - self.head.parameter_count()) * size_of::<f32>()
            + self.head.memory_bytes()
            + (self.hidden * (1 + 2 * GATES)) * size_of::<f32>()
    }

    fn predict(&self, input: &[f32]) -> Result<Vec<f32>, ModelError> {
        check_input(self.input_len(), input)?;
        let hidden = self.hidden;
        let mut state = vec![0.0_f32; hidden];
        let mut from_input = vec![0.0_f32; hidden * GATES];
        let mut from_state = vec![0.0_f32; hidden * GATES];
        for step in 0..self.steps {
            for row in 0..hidden * GATES {
                let weights = &self.input_weights[row * self.channels..(row + 1) * self.channels];
                let mut sum = self.input_bias[row];
                for (channel, weight) in weights.iter().enumerate() {
                    sum += weight * input[channel * self.steps + step];
                }
                from_input[row] = sum;
                let recurrent = &self.hidden_weights[row * hidden..(row + 1) * hidden];
                from_state[row] = self.hidden_bias[row]
                    + recurrent
                        .iter()
                        .zip(&state)
                        .map(|(weight, value)| weight * value)
                        .sum::<f32>();
            }
            for unit in 0..hidden {
                let reset = sigmoid(from_input[unit] + from_state[unit]);
                let update = sigmoid(from_input[hidden + unit] + from_state[hidden + unit]);
                let candidate =
                    (from_input[2 * hidden + unit] + reset * from_state[2 * hidden + unit]).tanh();
                state[unit] = (1.0 - update) * candidate + update * state[unit];
            }
        }
        let output = self.head.predict(&state)?;
        check_output(&output)?;
        Ok(output)
    }
}

fn sigmoid(value: f32) -> f32 {
    Activation::Sigmoid.apply(value)
}

#[cfg(test)]
mod tests {
    use super::{GruNetwork, GruWeights};
    use crate::{Activation, DenseLayer, DenseNetwork, Model, ModelError};

    fn identity_head() -> DenseNetwork {
        DenseNetwork::new(vec![
            DenseLayer::new(1, vec![1.0], vec![0.0], Activation::Identity).unwrap(),
        ])
        .unwrap()
    }

    fn zero_weights(channels: usize) -> GruWeights {
        GruWeights {
            input_weights: vec![0.0; 3 * channels],
            hidden_weights: vec![0.0; 3],
            input_bias: vec![0.0, 0.0, 1.0],
            hidden_bias: vec![0.0; 3],
        }
    }

    #[test]
    fn one_step_matches_the_gate_equations() {
        let network = GruNetwork::new(1, 1, 1, zero_weights(1), identity_head()).unwrap();
        let output = network.predict(&[7.0]).unwrap();
        assert!((output[0] - 0.5 * 1.0_f32.tanh()).abs() < 1e-6);
    }

    #[test]
    fn channels_are_the_rows_of_the_flat_input() {
        let mut weights = zero_weights(2);
        weights.input_weights = vec![0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        weights.input_bias = vec![0.0; 3];
        let network = GruNetwork::new(2, 2, 1, weights, identity_head()).unwrap();
        let first = network.predict(&[2.0, 9.0, 100.0, 100.0]).unwrap()[0];
        let second = network.predict(&[100.0, 100.0, 2.0, 9.0]).unwrap()[0];
        assert!((first - second).abs() > 1e-3);
    }

    #[test]
    fn the_state_carries_across_steps() {
        let mut weights = zero_weights(1);
        weights.input_weights = vec![0.0, 0.0, 1.0];
        weights.input_bias = vec![0.0; 3];
        let network = GruNetwork::new(1, 2, 1, weights, identity_head()).unwrap();
        let output = network.predict(&[1.0, 0.0]).unwrap()[0];
        assert!((output - 0.25 * 1.0_f32.tanh()).abs() < 1e-6);
        let reversed = network.predict(&[0.0, 1.0]).unwrap()[0];
        assert!((reversed - 0.5 * 1.0_f32.tanh()).abs() < 1e-6);
    }

    #[test]
    fn rejects_inconsistent_shapes_and_bad_inputs() {
        let bad = GruWeights { hidden_weights: vec![0.0; 2], ..zero_weights(1) };
        assert!(GruNetwork::new(1, 1, 1, bad, identity_head()).is_err());
        let bad = GruWeights { input_bias: vec![0.0; 2], ..zero_weights(1) };
        assert!(GruNetwork::new(1, 1, 1, bad, identity_head()).is_err());
        let bad = GruWeights { input_bias: vec![f32::NAN, 0.0, 0.0], ..zero_weights(1) };
        assert!(GruNetwork::new(1, 1, 1, bad, identity_head()).is_err());
        assert!(GruNetwork::new(0, 1, 1, zero_weights(1), identity_head()).is_err());
        let wide_head = DenseNetwork::new(vec![
            DenseLayer::new(2, vec![1.0, 1.0], vec![0.0], Activation::Identity).unwrap(),
        ])
        .unwrap();
        assert!(GruNetwork::new(1, 1, 1, zero_weights(1), wide_head).is_err());
        let network = GruNetwork::new(1, 2, 1, zero_weights(1), identity_head()).unwrap();
        assert_eq!(
            network.predict(&[1.0]),
            Err(ModelError::InputLength { expected: 2, actual: 1 })
        );
        assert_eq!(network.predict(&[1.0, f32::NAN]), Err(ModelError::NonFiniteInput { index: 1 }));
    }

    #[test]
    fn reports_its_size() {
        let network = GruNetwork::new(1, 4, 1, zero_weights(1), identity_head()).unwrap();
        assert_eq!(network.input_len(), 4);
        assert_eq!(network.output_len(), 1);
        assert_eq!(network.parameter_count(), 3 + 3 + 3 + 3 + 2);
        assert!(network.memory_bytes() > network.parameter_count() * 4);
    }
}
