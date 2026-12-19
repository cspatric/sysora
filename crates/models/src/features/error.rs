use thiserror::Error;

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum FeatureProblem {
    #[error("the specification lists no features")]
    NoFeatures,
    #[error("the specification lists {count} features but at most {limit} are allowed")]
    TooManyFeatures { count: usize, limit: usize },
    #[error("feature {index} has an empty series name")]
    EmptySeries { index: usize },
    #[error("feature {index} needs the field {field:?} for kind {kind:?}")]
    MissingField { index: usize, kind: &'static str, field: &'static str },
    #[error("feature {index} sets the field {field:?}, which kind {kind:?} does not use")]
    ForeignField { index: usize, kind: &'static str, field: &'static str },
    #[error("feature {index} has a window of {window} points but the limit is {limit}")]
    WindowSize { index: usize, window: usize, limit: usize },
    #[error("feature {index} lists no statistics or periods")]
    NothingRequested { index: usize },
    #[error("feature {index} requests the same statistic or period twice")]
    Repeated { index: usize },
    #[error("feature {index} has {actual} normalization values but {expected} are required")]
    NormalizationCount { index: usize, expected: usize, actual: usize },
    #[error("feature {index} has a mean or standard deviation that cannot normalize")]
    Normalization { index: usize },
    #[error("the specification produces {length} values but the limit is {limit}")]
    OutputSize { length: usize, limit: usize },
}

#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum Missing {
    #[error("{have} readings are available but {need} are needed")]
    Insufficient { have: usize, need: usize },
    #[error("the series cannot be observed")]
    Unavailable,
    #[error("a reading is not a finite number")]
    NonFinite,
    #[error("no wall clock time was supplied")]
    NoClock,
}

#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum ExtractError {
    #[error("{actual} readings were supplied for {expected} features")]
    ReadingCount { expected: usize, actual: usize },
    #[error("feature {feature} is not ready: {state}")]
    NotReady { feature: usize, state: Missing },
}
