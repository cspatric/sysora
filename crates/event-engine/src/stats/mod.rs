mod error;
mod ewma;
mod sketch;

pub use error::StatsError;
pub use ewma::{Ewma, EwmaOutcome};
pub use sketch::{
    DEFAULT_MAX_BUCKETS, DEFAULT_RELATIVE_ERROR, MAX_BUCKETS, MAX_RELATIVE_ERROR,
    MIN_RELATIVE_ERROR, MIN_VALUE, QuantileSketch, SKETCH_VERSION, SketchInsert, SketchState,
};
