use thiserror::Error;

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum StatsError {
    #[error("the half-life must be at least one millisecond and at most one year")]
    HalfLife,
    #[error("the relative error must be between 0.001 and 0.1")]
    RelativeError,
    #[error("the number of buckets must be between 2 and {max}")]
    MaxBuckets { max: usize },
    #[error("the sketches were built with different relative errors")]
    Incompatible,
    #[error("the count of observations would overflow")]
    Overflow,
    #[error("the sketch state is invalid: {0}")]
    State(&'static str),
}
