use std::io;
use std::path::PathBuf;

use thiserror::Error;

#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum LayerProblem {
    #[error("a dimension is zero")]
    Empty,
    #[error("{actual} weights were given but {expected} are required")]
    WeightCount { expected: usize, actual: usize },
    #[error("{actual} biases were given but {expected} are required")]
    BiasCount { expected: usize, actual: usize },
    #[error("a weight or bias is not finite")]
    NonFinite,
}

#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum ModelError {
    #[error("the network has no layers")]
    EmptyNetwork,
    #[error("layer {layer}: {problem}")]
    Layer { layer: usize, problem: LayerProblem },
    #[error("layer {layer} takes {expected} inputs but the previous layer produces {actual}")]
    LayerChain { layer: usize, expected: usize, actual: usize },
    #[error("expected {expected} inputs but received {actual}")]
    InputLength { expected: usize, actual: usize },
    #[error("input {index} is not finite")]
    NonFiniteInput { index: usize },
    #[error("the model produced a value that is not finite")]
    NonFiniteOutput,
}

#[derive(Debug, Error)]
pub enum WeightsError {
    #[error("the weight file is not valid safetensors: {0}")]
    Format(#[from] safetensors::SafeTensorError),
    #[error("tensor {name:?} is missing")]
    MissingTensor { name: String },
    #[error("tensor {name:?} has dtype {found} but f32 is required")]
    Dtype { name: String, found: String },
    #[error("tensor {name:?} has shape {found:?} but {expected:?} is required")]
    Shape { name: String, expected: Vec<usize>, found: Vec<usize> },
    #[error("tensor {name:?} has shape {found:?} but a weight needs [outputs, inputs]")]
    NotMatrix { name: String, found: Vec<usize> },
    #[error("the file holds layer {index} but the manifest lists only {activations} activations")]
    UnexpectedLayer { index: usize, activations: usize },
    #[error("the manifest lists no activations")]
    NoActivations,
    #[error(transparent)]
    Network(#[from] ModelError),
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum InputProblem {
    #[error("the window is zero")]
    EmptyWindow,
    #[error("no features are listed")]
    NoFeatures,
    #[error("feature {index} has an empty series name")]
    EmptySeries { index: usize },
    #[error("feature {index} has a mean or standard deviation that cannot normalize")]
    Normalization { index: usize },
    #[error("the interval is zero")]
    ZeroInterval,
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum ManifestProblem {
    #[error("a model id is empty")]
    EmptyId,
    #[error("model id {id:?} appears more than once")]
    DuplicateId { id: String },
    #[error("model {id:?} names {file:?}, which is not a plain file name")]
    UnsafeFileName { id: String, file: String },
    #[error("model {id:?} has a malformed sha256 digest")]
    MalformedDigest { id: String },
    #[error("model {id:?} has an invalid input specification: {problem}")]
    Input { id: String, problem: InputProblem },
    #[error("model {id:?} has thresholds outside 0 < warning <= critical <= 1")]
    Thresholds { id: String },
    #[error(
        "model {id:?} names the feature specification {spec:?} version {version}, which this build does not implement"
    )]
    Spec { id: String, spec: String, version: u32 },
    #[error("model {id:?} has an invalid feature list: {problem}")]
    Features { id: String, problem: crate::FeatureProblem },
    #[error("model {id:?} lists no outputs")]
    NoOutputs { id: String },
    #[error("model {id:?} has an empty or repeated output name {name:?}")]
    OutputName { id: String, name: String },
    #[error("model {id:?} output {output:?} has an invalid calibration: {problem}")]
    Calibration { id: String, output: String, problem: crate::CalibrationProblem },
}

#[derive(Debug, Error)]
pub enum PackError {
    #[error("cannot read {}: {source}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot parse {}: {source}", path.display())]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("manifest schema {found} is not supported; this build reads schemas up to {supported}")]
    UnsupportedSchema { found: u32, supported: u32 },
    #[error("invalid manifest: {0}")]
    Invalid(#[from] ManifestProblem),
}
