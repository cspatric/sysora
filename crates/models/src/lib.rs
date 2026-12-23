#![doc = include_str!("../README.md")]

mod activation;
mod arch;
mod budget;
mod calibration;
mod dense;
mod digest;
mod error;
mod features;
mod input;
mod manifest;
mod manifest2;
mod mode;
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
pub use calibration::{Calibration, CalibrationProblem, MAX_PERCENTILE_POINTS, OutputSpec};
pub use dense::{DenseLayer, DenseNetwork};
pub use digest::{sha256_file_hex, sha256_hex};
pub use error::{InputProblem, LayerProblem, ManifestProblem, ModelError, PackError, WeightsError};
pub use features::{
    CLIP, ExtractError, Extraction, FeatureDef, FeatureProblem, FeatureSet, Kind, MAX_FEATURES,
    MAX_OUTPUT, MAX_POINTS, Missing, Period, Reading, SPEC_ID, SPEC_VERSION, Statistic,
};
pub use input::{Feature, InputSpec};
pub use manifest::{Manifest, ModelEntry, SCHEMA, SpecRef, Tier};
pub use manifest2::{EntryV2, InputV2, ManifestV2, SCHEMA_V2};
pub use mode::Mode;
pub use model::Model;
pub use pack::{
    LoadReport, LoadSummary, LoadedModel, MANIFEST_FILE, ModelPack, ModelSummary, RejectedModel,
    Rejection, Verification,
};
pub use thresholds::Thresholds;
