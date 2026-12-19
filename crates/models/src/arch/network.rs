use std::fmt;
use std::str::FromStr;

use safetensors::SafeTensors;
use serde::{Deserialize, Serialize};

use super::precision::Precision;
use super::{AutoencoderNetwork, GruNetwork, TcnNetwork};
use crate::{Activation, DenseNetwork, Model, ModelError, WeightsError};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Architecture {
    Mlp,
    Gru,
    Tcn,
    Autoencoder,
}

impl Architecture {
    pub const ALL: [Self; 4] = [Self::Mlp, Self::Gru, Self::Tcn, Self::Autoencoder];

    pub fn name(self) -> &'static str {
        match self {
            Self::Mlp => "mlp",
            Self::Gru => "gru",
            Self::Tcn => "tcn",
            Self::Autoencoder => "autoencoder",
        }
    }

    pub fn reads_sequences(self) -> bool {
        matches!(self, Self::Gru | Self::Tcn)
    }
}

impl fmt::Display for Architecture {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

impl FromStr for Architecture {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|architecture| architecture.name() == text)
            .ok_or_else(|| text.to_owned())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Network {
    Dense(DenseNetwork),
    Gru(GruNetwork),
    Tcn(TcnNetwork),
    Autoencoder(AutoencoderNetwork),
}

impl Network {
    pub fn from_safetensors(
        architecture: Architecture,
        bytes: &[u8],
        activations: &[Activation],
        precision: Precision,
        input_len: usize,
    ) -> Result<Self, WeightsError> {
        if activations.is_empty() {
            return Err(WeightsError::NoActivations);
        }
        let tensors = SafeTensors::deserialize(bytes)?;
        Ok(match architecture {
            Architecture::Mlp => {
                Self::Dense(DenseNetwork::from_tensors(&tensors, activations, precision)?)
            }
            Architecture::Gru => {
                Self::Gru(GruNetwork::from_tensors(&tensors, activations, precision, input_len)?)
            }
            Architecture::Tcn => {
                Self::Tcn(TcnNetwork::from_tensors(&tensors, activations, precision, input_len)?)
            }
            Architecture::Autoencoder => Self::Autoencoder(AutoencoderNetwork::from_tensors(
                &tensors,
                activations,
                precision,
            )?),
        })
    }

    pub fn architecture(&self) -> Architecture {
        match self {
            Self::Dense(_) => Architecture::Mlp,
            Self::Gru(_) => Architecture::Gru,
            Self::Tcn(_) => Architecture::Tcn,
            Self::Autoencoder(_) => Architecture::Autoencoder,
        }
    }

    pub fn parameter_count(&self) -> usize {
        match self {
            Self::Dense(network) => network.parameter_count(),
            Self::Gru(network) => network.parameter_count(),
            Self::Tcn(network) => network.parameter_count(),
            Self::Autoencoder(network) => network.parameter_count(),
        }
    }

    pub fn channels(&self) -> Option<usize> {
        match self {
            Self::Gru(network) => Some(network.channels()),
            Self::Tcn(network) => Some(network.channels()),
            Self::Dense(_) | Self::Autoencoder(_) => None,
        }
    }

    fn inner(&self) -> &dyn Model {
        match self {
            Self::Dense(network) => network,
            Self::Gru(network) => network,
            Self::Tcn(network) => network,
            Self::Autoencoder(network) => network,
        }
    }
}

impl Model for Network {
    fn input_len(&self) -> usize {
        self.inner().input_len()
    }

    fn output_len(&self) -> usize {
        self.inner().output_len()
    }

    fn memory_bytes(&self) -> usize {
        self.inner().memory_bytes()
    }

    fn predict(&self, input: &[f32]) -> Result<Vec<f32>, ModelError> {
        self.inner().predict(input)
    }
}

#[cfg(test)]
mod tests {
    use super::Architecture;

    #[test]
    fn names_round_trip() {
        for architecture in Architecture::ALL {
            assert_eq!(architecture.name().parse::<Architecture>(), Ok(architecture));
            assert_eq!(architecture.to_string(), architecture.name());
        }
        assert_eq!("transformer".parse::<Architecture>(), Err("transformer".to_owned()));
    }

    #[test]
    fn only_the_recurrent_and_convolutional_networks_read_sequences() {
        let sequence: Vec<_> =
            Architecture::ALL.into_iter().filter(|a| a.reads_sequences()).collect();
        assert_eq!(sequence, [Architecture::Gru, Architecture::Tcn]);
    }
}
