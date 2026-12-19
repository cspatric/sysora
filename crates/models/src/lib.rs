#![doc = include_str!("../README.md")]

mod activation;
mod arch;
mod budget;
mod dense;
mod digest;
mod error;
mod features;
mod input;
mod manifest;
mod model;
mod pack;
mod thresholds;
mod weights;

#[cfg(test)]
mod testing;

pub use activation::Activation;
pub use arch::{
    Architecture, AutoencoderNetwork, ConvLayer, GruNetwork, GruWeights, MAX_TCN_LAYERS, Network,
    Precision, TcnNetwork,
};
pub use budget::MemoryBudget;
pub use dense::{DenseLayer, DenseNetwork};
pub use digest::{sha256_file_hex, sha256_hex};
pub use error::{InputProblem, LayerProblem, ManifestProblem, ModelError, PackError, WeightsError};
pub use features::{
    CLIP, ExtractError, Extraction, FeatureDef, FeatureProblem, FeatureSet, Kind, MAX_FEATURES,
    MAX_OUTPUT, MAX_POINTS, Missing, Period, Reading, SPEC_ID, SPEC_VERSION, Statistic,
};
pub use input::{Feature, InputSpec};
pub use manifest::{Manifest, ModelEntry, SCHEMA, Tier};
pub use model::Model;
pub use pack::{
    LoadReport, LoadSummary, LoadedModel, MANIFEST_FILE, ModelPack, ModelSummary, RejectedModel,
    Rejection, Verification,
};
pub use thresholds::Thresholds;
