mod assurance;
mod curvature;
mod damped;
mod engine;
mod limits;
mod outcome;
mod reach;
pub(crate) mod robust;
mod seasonal;
mod segment;
mod settings;

pub use engine::forecast;
pub use limits::{DEFAULT_SERIES, EXHAUSTION_LIMITS, ExhaustionLimit, exhaustion_limit};
pub use outcome::{
    Answer, Assurance, Confidence, Curvature, Downgrade, GapNote, Model, NoTrend, NotExhausting,
    Prediction, Reach, Seasonality, Shortage, Slope, Spread, TimeToLimit, Unfitted, Verdict,
    WindowUsed,
};
pub use settings::{
    Heading, MAX_HORIZON, MIN_POINTS_FLOOR, Method, SeasonalMode, Settings, Target,
};

pub(crate) use damped::{MAX_STEPS, fit as fit_damped, regrid};
pub(crate) use reach::{Crossing, LineReach, line_reach, margin, toward_of};
pub(crate) use segment::median_step_seconds;
