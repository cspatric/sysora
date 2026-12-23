use std::fmt;

use serde::de::{SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use super::StatsError;

pub const SKETCH_VERSION: u32 = 1;
pub const DEFAULT_RELATIVE_ERROR: f64 = 0.01;
pub const MIN_RELATIVE_ERROR: f64 = 0.001;
pub const MAX_RELATIVE_ERROR: f64 = 0.1;
pub const DEFAULT_MAX_BUCKETS: usize = 2_048;
pub const MAX_BUCKETS: usize = 4_096;
pub const MIN_VALUE: f64 = 1e-9;

const KEY_OFFSET: i32 = 1 << 20;
const MAX_KEY: i32 = KEY_OFFSET + 400_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SketchInsert {
    Accepted,
    NotFinite,
    Full,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Bucket {
    key: i32,
    count: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "SketchState", into = "SketchState")]
pub struct QuantileSketch {
    relative_error: f64,
    max_buckets: usize,
    ln_gamma: f64,
    buckets: Vec<Bucket>,
    count: u64,
    min: f64,
    max: f64,
    collapsed_key: Option<i32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SketchState {
    pub version: u32,
    pub relative_error: f64,
    pub max_buckets: u32,
    pub count: u64,
    pub min: f64,
    pub max: f64,
    pub collapsed_key: Option<i32>,
    #[serde(deserialize_with = "bounded_buckets")]
    pub buckets: Vec<(i32, u64)>,
}

fn bounded_buckets<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<(i32, u64)>, D::Error> {
    struct Bounded;

    impl<'de> Visitor<'de> for Bounded {
        type Value = Vec<(i32, u64)>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(formatter, "at most {MAX_BUCKETS} buckets")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut buckets = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(MAX_BUCKETS));
            while let Some(bucket) = seq.next_element::<(i32, u64)>()? {
                if buckets.len() >= MAX_BUCKETS {
                    return Err(serde::de::Error::custom(format!(
                        "more than {MAX_BUCKETS} buckets"
                    )));
                }
                buckets.push(bucket);
            }
            Ok(buckets)
        }
    }

    deserializer.deserialize_seq(Bounded)
}

impl From<QuantileSketch> for SketchState {
    fn from(sketch: QuantileSketch) -> Self {
        Self::from(&sketch)
    }
}

impl From<&QuantileSketch> for SketchState {
    fn from(sketch: &QuantileSketch) -> Self {
        Self {
            version: SKETCH_VERSION,
            relative_error: sketch.relative_error,
            max_buckets: u32::try_from(sketch.max_buckets).unwrap_or(u32::MAX),
            count: sketch.count,
            min: if sketch.count == 0 { 0.0 } else { sketch.min },
            max: if sketch.count == 0 { 0.0 } else { sketch.max },
            collapsed_key: sketch.collapsed_key,
            buckets: sketch.buckets.iter().map(|bucket| (bucket.key, bucket.count)).collect(),
        }
    }
}

impl TryFrom<SketchState> for QuantileSketch {
    type Error = StatsError;

    fn try_from(state: SketchState) -> Result<Self, StatsError> {
        if state.version != SKETCH_VERSION {
            return Err(StatsError::State("unknown version"));
        }
        let max_buckets = usize::try_from(state.max_buckets)
            .map_err(|_| StatsError::MaxBuckets { max: MAX_BUCKETS })?;
        let mut sketch = Self::new(state.relative_error, max_buckets)?;
        if state.buckets.len() > max_buckets {
            return Err(StatsError::State("more buckets than the declared maximum"));
        }
        let mut total: u64 = 0;
        let mut previous: Option<i32> = None;
        for (key, count) in &state.buckets {
            if *count == 0 {
                return Err(StatsError::State("an empty bucket"));
            }
            if key.abs() > MAX_KEY || (*key != 0 && key.abs() <= KEY_OFFSET - 20_000) {
                return Err(StatsError::State("a bucket key is out of range"));
            }
            if previous.is_some_and(|before| before >= *key) {
                return Err(StatsError::State("the bucket keys are not strictly increasing"));
            }
            previous = Some(*key);
            total = total.checked_add(*count).ok_or(StatsError::Overflow)?;
        }
        if total != state.count {
            return Err(StatsError::State("the bucket counts do not add up to the count"));
        }
        if state.count > 0 {
            if !state.min.is_finite() || !state.max.is_finite() || state.min > state.max {
                return Err(StatsError::State("the minimum and maximum are not valid"));
            }
            let (Some(first), Some(last)) = (state.buckets.first(), state.buckets.last()) else {
                return Err(StatsError::State("a count without buckets"));
            };
            if sketch.key_of(state.min) > first.0.saturating_add(1)
                || (sketch.key_of(state.max) - last.0).abs() > 1
            {
                return Err(StatsError::State("the extremes do not match the buckets"));
            }
        }
        if let Some(key) = state.collapsed_key
            && !state.buckets.iter().any(|bucket| bucket.0 == key)
        {
            return Err(StatsError::State("the collapsed bucket does not exist"));
        }
        sketch.buckets =
            state.buckets.into_iter().map(|(key, count)| Bucket { key, count }).collect();
        sketch.count = state.count;
        sketch.min = state.min;
        sketch.max = state.max;
        sketch.collapsed_key = state.collapsed_key;
        Ok(sketch)
    }
}

impl Default for QuantileSketch {
    fn default() -> Self {
        Self::with_defaults()
    }
}

impl QuantileSketch {
    pub fn new(relative_error: f64, max_buckets: usize) -> Result<Self, StatsError> {
        if !(MIN_RELATIVE_ERROR..=MAX_RELATIVE_ERROR).contains(&relative_error) {
            return Err(StatsError::RelativeError);
        }
        if !(2..=MAX_BUCKETS).contains(&max_buckets) {
            return Err(StatsError::MaxBuckets { max: MAX_BUCKETS });
        }
        let gamma = (1.0 + relative_error) / (1.0 - relative_error);
        Ok(Self {
            relative_error,
            max_buckets,
            ln_gamma: gamma.ln(),
            buckets: Vec::new(),
            count: 0,
            min: 0.0,
            max: 0.0,
            collapsed_key: None,
        })
    }

    pub fn with_defaults() -> Self {
        Self {
            relative_error: DEFAULT_RELATIVE_ERROR,
            max_buckets: DEFAULT_MAX_BUCKETS,
            ln_gamma: ((1.0 + DEFAULT_RELATIVE_ERROR) / (1.0 - DEFAULT_RELATIVE_ERROR)).ln(),
            buckets: Vec::new(),
            count: 0,
            min: 0.0,
            max: 0.0,
            collapsed_key: None,
        }
    }

    pub fn relative_error(&self) -> f64 {
        self.relative_error
    }

    pub fn max_buckets(&self) -> usize {
        self.max_buckets
    }

    pub fn count(&self) -> u64 {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn min(&self) -> Option<f64> {
        (self.count > 0).then_some(self.min)
    }

    pub fn max(&self) -> Option<f64> {
        (self.count > 0).then_some(self.max)
    }

    pub fn bucket_count(&self) -> usize {
        self.buckets.len()
    }

    pub fn has_collapsed(&self) -> bool {
        self.collapsed_key.is_some()
    }

    pub fn memory_bytes(&self) -> usize {
        size_of::<Self>() + self.buckets.capacity() * size_of::<Bucket>()
    }

    pub const fn memory_bound(max_buckets: usize) -> usize {
        size_of::<Self>() + 2 * (max_buckets + 1) * size_of::<Bucket>()
    }

    pub fn state(&self) -> SketchState {
        SketchState::from(self)
    }

    fn key_of(&self, value: f64) -> i32 {
        let magnitude = value.abs();
        if magnitude < MIN_VALUE {
            return 0;
        }
        #[allow(clippy::cast_possible_truncation)]
        let index = (magnitude.ln() / self.ln_gamma).ceil() as i32;
        let key = index.saturating_add(KEY_OFFSET).min(MAX_KEY);
        if value < 0.0 { -key } else { key }
    }

    fn estimate(&self, key: i32) -> f64 {
        if key == 0 {
            return 0.0;
        }
        let index = f64::from(key.abs() - KEY_OFFSET);
        let gamma = self.ln_gamma.exp();
        let magnitude = 2.0 * (index * self.ln_gamma).exp() / (gamma + 1.0);
        if key < 0 { -magnitude } else { magnitude }
    }

    pub fn insert(&mut self, value: f64) -> SketchInsert {
        if !value.is_finite() {
            return SketchInsert::NotFinite;
        }
        if self.count == u64::MAX {
            return SketchInsert::Full;
        }
        let key = self.key_of(value);
        match self.buckets.binary_search_by_key(&key, |bucket| bucket.key) {
            Ok(position) => self.buckets[position].count += 1,
            Err(position) => {
                self.buckets.insert(position, Bucket { key, count: 1 });
                self.collapse();
            }
        }
        if self.count == 0 {
            self.min = value;
            self.max = value;
        } else {
            self.min = self.min.min(value);
            self.max = self.max.max(value);
        }
        self.count += 1;
        SketchInsert::Accepted
    }

    fn collapse(&mut self) {
        while self.buckets.len() > self.max_buckets {
            let lowest = self.buckets.remove(0);
            let next = &mut self.buckets[0];
            next.count += lowest.count;
            let key = next.key;
            self.collapsed_key = Some(self.collapsed_key.map_or(key, |before| before.max(key)));
        }
    }

    pub fn merge(&mut self, other: &Self) -> Result<(), StatsError> {
        #[allow(clippy::float_cmp)]
        if self.relative_error != other.relative_error {
            return Err(StatsError::Incompatible);
        }
        let count = self.count.checked_add(other.count).ok_or(StatsError::Overflow)?;
        if other.count == 0 {
            return Ok(());
        }
        let mut merged =
            Vec::with_capacity((self.buckets.len() + other.buckets.len()).min(2 * MAX_BUCKETS));
        let (mut left, mut right) =
            (self.buckets.iter().peekable(), other.buckets.iter().peekable());
        loop {
            match (left.peek(), right.peek()) {
                (Some(a), Some(b)) if a.key == b.key => {
                    merged.push(Bucket { key: a.key, count: a.count + b.count });
                    left.next();
                    right.next();
                }
                (Some(a), other) if other.is_none_or(|b| a.key < b.key) => {
                    merged.push(**a);
                    left.next();
                }
                (_, Some(b)) => {
                    merged.push(**b);
                    right.next();
                }
                (_, None) => break,
            }
        }
        if self.count == 0 {
            self.min = other.min;
            self.max = other.max;
        } else {
            self.min = self.min.min(other.min);
            self.max = self.max.max(other.max);
        }
        self.collapsed_key = match (self.collapsed_key, other.collapsed_key) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        self.buckets = merged;
        self.count = count;
        self.collapse();
        self.buckets.shrink_to(self.max_buckets + 1);
        Ok(())
    }

    pub fn quantile(&self, q: f64) -> Option<f64> {
        if self.count == 0 || !(0.0..=1.0).contains(&q) {
            return None;
        }
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        let rank = (q * (self.count - 1) as f64).floor() as u64;
        Some(self.value_at_rank(rank.min(self.count - 1)))
    }

    fn value_at_rank(&self, rank: u64) -> f64 {
        if rank == 0 {
            return self.min;
        }
        if rank == self.count - 1 {
            return self.max;
        }
        let mut seen = 0_u64;
        for bucket in &self.buckets {
            seen += bucket.count;
            if seen > rank {
                return self.estimate(bucket.key).clamp(self.min, self.max);
            }
        }
        self.max
    }

    pub fn guaranteed(&self, q: f64) -> bool {
        let Some(collapsed) = self.collapsed_key else {
            return self.count > 0 && (0.0..=1.0).contains(&q);
        };
        if self.count == 0 || !(0.0..=1.0).contains(&q) {
            return false;
        }
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        let rank = ((q * (self.count - 1) as f64).floor() as u64).min(self.count - 1);
        if rank == 0 || rank == self.count - 1 {
            return true;
        }
        let mut seen = 0_u64;
        for bucket in &self.buckets {
            seen += bucket.count;
            if seen > rank {
                return bucket.key > collapsed;
            }
        }
        true
    }
}
