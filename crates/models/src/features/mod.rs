mod error;
mod extract;
mod spec;

pub use error::{ExtractError, FeatureProblem, Missing};
pub use extract::{Extraction, FeatureSet, Reading};
pub use spec::{
    CLIP, FeatureDef, Kind, MAX_FEATURES, MAX_OUTPUT, MAX_POINTS, Period, SPEC_ID, SPEC_VERSION,
    Statistic,
};
