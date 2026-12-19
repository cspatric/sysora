use std::f64::consts::TAU;

use super::spec::{MAX_FEATURES, MAX_OUTPUT, Shape};
use super::{ExtractError, FeatureDef, FeatureProblem, Missing, Period, Statistic};
use crate::InputSpec;

const SECONDS_PER_DAY: f64 = 86_400.0;
const SECONDS_PER_WEEK: f64 = 604_800.0;
const THURSDAY_OFFSET_SECONDS: f64 = 3.0 * SECONDS_PER_DAY;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reading<'a> {
    Ready(&'a [f64]),
    Insufficient { have: usize, need: usize },
    Unavailable,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Extraction {
    pub values: Vec<f32>,
    pub missing: Vec<(usize, Missing)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FeatureSet {
    defs: Vec<FeatureDef>,
    shapes: Vec<Shape>,
    output_len: usize,
}

impl FeatureSet {
    pub fn new(defs: Vec<FeatureDef>) -> Result<Self, FeatureProblem> {
        if defs.is_empty() {
            return Err(FeatureProblem::NoFeatures);
        }
        if defs.len() > MAX_FEATURES {
            return Err(FeatureProblem::TooManyFeatures { count: defs.len(), limit: MAX_FEATURES });
        }
        let shapes = defs
            .iter()
            .enumerate()
            .map(|(index, def)| def.compile(index))
            .collect::<Result<Vec<_>, _>>()?;
        let output_len = defs
            .iter()
            .zip(&shapes)
            .map(|(def, shape)| shape.width() + usize::from(def.optional))
            .fold(0_usize, usize::saturating_add);
        if output_len > MAX_OUTPUT {
            return Err(FeatureProblem::OutputSize { length: output_len, limit: MAX_OUTPUT });
        }
        Ok(Self { defs, shapes, output_len })
    }

    pub fn from_input_spec(spec: &InputSpec) -> Result<Self, FeatureProblem> {
        Self::new(
            spec.features
                .iter()
                .map(|feature| {
                    let mut def =
                        FeatureDef::window(&feature.series, spec.window, feature.mean, feature.std);
                    def.labels.clone_from(&feature.labels);
                    def
                })
                .collect(),
        )
    }

    pub fn defs(&self) -> &[FeatureDef] {
        &self.defs
    }

    pub fn len(&self) -> usize {
        self.defs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.defs.is_empty()
    }

    pub fn output_len(&self) -> usize {
        self.output_len
    }

    pub fn sequence_shape(&self) -> Option<(usize, usize)> {
        let steps = match self.shapes.first()? {
            Shape::Window { window, .. } | Shape::Delta { window, .. } => *window,
            _ => return None,
        };
        let uniform = self.defs.iter().zip(&self.shapes).all(|(def, shape)| {
            !def.optional
                && matches!(shape, Shape::Window { window, .. } | Shape::Delta { window, .. } if *window == steps)
        });
        uniform.then_some((self.defs.len(), steps))
    }

    pub fn points_needed(&self, index: usize) -> usize {
        self.shapes.get(index).map_or(0, Shape::points_needed)
    }

    pub fn extract(
        &self,
        readings: &[Reading<'_>],
        clock_secs: Option<f64>,
    ) -> Result<Extraction, ExtractError> {
        if readings.len() != self.defs.len() {
            return Err(ExtractError::ReadingCount {
                expected: self.defs.len(),
                actual: readings.len(),
            });
        }
        let mut values = Vec::with_capacity(self.output_len);
        let mut missing = Vec::new();
        for (index, ((def, shape), reading)) in
            self.defs.iter().zip(&self.shapes).zip(readings).enumerate()
        {
            match compute(shape, *reading, clock_secs) {
                Ok(part) => {
                    values.extend(part);
                    if def.optional {
                        values.push(1.0);
                    }
                }
                Err(state) if def.optional => {
                    values.extend(std::iter::repeat_n(0.0, shape.width()));
                    values.push(0.0);
                    missing.push((index, state));
                }
                Err(state) => return Err(ExtractError::NotReady { feature: index, state }),
            }
        }
        Ok(Extraction { values, missing })
    }
}

fn compute(
    shape: &Shape,
    reading: Reading<'_>,
    clock_secs: Option<f64>,
) -> Result<Vec<f32>, Missing> {
    if let Shape::Calendar { periods } = shape {
        let secs = clock_secs.filter(|secs| secs.is_finite()).ok_or(Missing::NoClock)?;
        return Ok(periods.iter().flat_map(|period| cycle(*period, secs)).collect());
    }
    let need = shape.points_needed();
    let points = match reading {
        Reading::Ready(points) if points.len() >= need => &points[points.len() - need..],
        Reading::Ready(points) => {
            return Err(Missing::Insufficient { have: points.len(), need });
        }
        Reading::Insufficient { have, need } => return Err(Missing::Insufficient { have, need }),
        Reading::Unavailable => return Err(Missing::Unavailable),
    };
    if !points.iter().all(|value| value.is_finite()) {
        return Err(Missing::NonFinite);
    }
    Ok(match shape {
        Shape::Window { scale, .. } => points.iter().map(|value| scale.apply(*value)).collect(),
        Shape::Delta { scale, .. } => {
            points.windows(2).map(|pair| scale.apply(pair[1] - pair[0])).collect()
        }
        Shape::Summary { stats, scales, .. } => stats
            .iter()
            .zip(scales)
            .map(|(statistic, scale)| scale.apply(statistic_of(*statistic, points)))
            .collect(),
        Shape::Calendar { .. } => Vec::new(),
    })
}

fn cycle(period: Period, secs: f64) -> [f32; 2] {
    let fraction = match period {
        Period::Hour => secs.rem_euclid(SECONDS_PER_DAY) / SECONDS_PER_DAY,
        Period::Weekday => {
            (secs + THURSDAY_OFFSET_SECONDS).rem_euclid(SECONDS_PER_WEEK) / SECONDS_PER_WEEK
        }
    };
    [narrow((TAU * fraction).sin()), narrow((TAU * fraction).cos())]
}

#[allow(clippy::cast_precision_loss)]
fn statistic_of(statistic: Statistic, points: &[f64]) -> f64 {
    let count = points.len() as f64;
    let last = points[points.len() - 1];
    let first = points[0];
    match statistic {
        Statistic::Last => last,
        Statistic::Change => last - first,
        Statistic::Min => points.iter().copied().fold(f64::INFINITY, f64::min),
        Statistic::Max => points.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        Statistic::Mean => points.iter().sum::<f64>() / count,
        Statistic::Std => {
            let mean = points.iter().sum::<f64>() / count;
            (points.iter().map(|value| (value - mean).powi(2)).sum::<f64>() / count).sqrt()
        }
        Statistic::Slope => {
            let mean = points.iter().sum::<f64>() / count;
            let centre = (count - 1.0) / 2.0;
            let mut covariance = 0.0;
            let mut spread = 0.0;
            for (index, value) in points.iter().enumerate() {
                let offset = index as f64 - centre;
                covariance += offset * (value - mean);
                spread += offset * offset;
            }
            covariance / spread
        }
    }
}

#[allow(clippy::cast_possible_truncation)]
fn narrow(value: f64) -> f32 {
    value as f32
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{ExtractError, FeatureSet, Reading};
    use crate::features::{FeatureDef, FeatureProblem, Missing, Period, Statistic};
    use crate::{Feature, InputSpec};

    fn close(actual: f32, expected: f64) {
        assert!((f64::from(actual) - expected).abs() < 1e-6, "{actual} != {expected}");
    }

    fn one(def: FeatureDef) -> FeatureSet {
        FeatureSet::new(vec![def]).unwrap()
    }

    #[test]
    fn window_keeps_the_newest_points_and_normalizes() {
        let set = one(FeatureDef::window("a.b", 2, 10.0, 2.0));
        let result = set.extract(&[Reading::Ready(&[0.0, 12.0, 16.0])], None).unwrap();
        assert_eq!(result.values, [1.0, 3.0]);
        assert_eq!(result.missing, Vec::new());
    }

    #[test]
    fn window_clips_to_the_documented_bound() {
        let set = one(FeatureDef::window("a.b", 2, 0.0, 1.0));
        let result = set.extract(&[Reading::Ready(&[1e9, -1e9])], None).unwrap();
        assert_eq!(result.values, [10.0, -10.0]);
    }

    #[test]
    fn delta_needs_one_more_point_than_its_window() {
        let set = one(FeatureDef::delta("a.b", 3, 0.0, 1.0));
        assert_eq!(set.points_needed(0), 4);
        let result = set.extract(&[Reading::Ready(&[1.0, 3.0, 2.0, 6.0])], None).unwrap();
        assert_eq!(result.values, [2.0, -1.0, 4.0]);
    }

    #[test]
    fn summary_statistics_match_hand_computed_values() {
        let stats = [
            Statistic::Last,
            Statistic::Mean,
            Statistic::Std,
            Statistic::Min,
            Statistic::Max,
            Statistic::Slope,
            Statistic::Change,
        ];
        let set = one(FeatureDef::summary("a.b", 4, &stats, &[(0.0, 1.0); 7]));
        let result = set.extract(&[Reading::Ready(&[1.0, 2.0, 3.0, 6.0])], None).unwrap();
        let [last, mean, std, min, max, slope, change] = result.values[..] else {
            panic!("seven values expected");
        };
        assert_eq!((last, mean, min, max, change), (6.0, 3.0, 1.0, 6.0, 5.0));
        close(std, 3.5_f64.sqrt());
        close(slope, 1.6);
    }

    #[test]
    fn calendar_cycles_start_at_midnight_on_a_thursday() {
        let set = one(FeatureDef::calendar(&[Period::Hour, Period::Weekday]));
        let result = set.extract(&[Reading::Unavailable], Some(0.0)).unwrap();
        let tau = std::f64::consts::TAU;
        close(result.values[0], 0.0);
        close(result.values[1], 1.0);
        close(result.values[2], (tau * 3.0 / 7.0).sin());
        close(result.values[3], (tau * 3.0 / 7.0).cos());
        let noon = set.extract(&[Reading::Unavailable], Some(43_200.0)).unwrap();
        close(noon.values[1], -1.0);
    }

    #[test]
    fn missing_data_stops_extraction_and_names_the_feature() {
        let set = FeatureSet::new(vec![
            FeatureDef::window("a.b", 3, 0.0, 1.0),
            FeatureDef::window("c.d", 3, 0.0, 1.0),
        ])
        .unwrap();
        let ready = Reading::Ready(&[1.0, 2.0, 3.0]);
        assert_eq!(
            set.extract(&[ready, Reading::Unavailable], None),
            Err(ExtractError::NotReady { feature: 1, state: Missing::Unavailable })
        );
        assert_eq!(
            set.extract(&[Reading::Ready(&[1.0, 2.0]), ready], None),
            Err(ExtractError::NotReady {
                feature: 0,
                state: Missing::Insufficient { have: 2, need: 3 }
            })
        );
        assert_eq!(
            set.extract(&[ready, Reading::Insufficient { have: 1, need: 3 }], None),
            Err(ExtractError::NotReady {
                feature: 1,
                state: Missing::Insufficient { have: 1, need: 3 }
            })
        );
        assert_eq!(
            set.extract(&[ready], None),
            Err(ExtractError::ReadingCount { expected: 2, actual: 1 })
        );
    }

    #[test]
    fn a_non_finite_reading_is_never_passed_on() {
        let set = one(FeatureDef::window("a.b", 3, 0.0, 1.0));
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(
                set.extract(&[Reading::Ready(&[1.0, bad, 2.0])], None),
                Err(ExtractError::NotReady { feature: 0, state: Missing::NonFinite })
            );
        }
    }

    #[test]
    fn calendar_without_a_clock_is_not_ready() {
        let set = one(FeatureDef::calendar(&[Period::Hour]));
        for clock in [None, Some(f64::NAN)] {
            assert_eq!(
                set.extract(&[Reading::Unavailable], clock),
                Err(ExtractError::NotReady { feature: 0, state: Missing::NoClock })
            );
        }
    }

    #[test]
    fn optional_features_become_zeros_with_an_explicit_mask() {
        let set = FeatureSet::new(vec![
            FeatureDef::window("a.b", 1, 0.0, 1.0),
            FeatureDef::window("c.d", 2, 0.0, 1.0).optional(),
        ])
        .unwrap();
        assert_eq!(set.output_len(), 4);
        let absent = set.extract(&[Reading::Ready(&[4.0]), Reading::Unavailable], None).unwrap();
        assert_eq!(absent.values, [4.0, 0.0, 0.0, 0.0]);
        assert_eq!(absent.missing, [(1, Missing::Unavailable)]);
        let present =
            set.extract(&[Reading::Ready(&[4.0]), Reading::Ready(&[1.0, 2.0])], None).unwrap();
        assert_eq!(present.values, [4.0, 1.0, 2.0, 1.0]);
        assert_eq!(present.missing, Vec::new());
    }

    #[test]
    fn structural_problems_are_rejected() {
        let window = |window: Option<usize>, mean: Option<f64>, std: Option<f64>| FeatureDef {
            window,
            mean,
            std,
            ..FeatureDef::window("a.b", 1, 0.0, 1.0)
        };
        let reject = |def: FeatureDef| FeatureSet::new(vec![def]).unwrap_err();
        assert_eq!(FeatureSet::new(Vec::new()).unwrap_err(), FeatureProblem::NoFeatures);
        assert!(matches!(
            reject(FeatureDef::window(" ", 3, 0.0, 1.0)),
            FeatureProblem::EmptySeries { .. }
        ));
        assert!(matches!(
            reject(window(None, Some(0.0), Some(1.0))),
            FeatureProblem::MissingField { .. }
        ));
        assert!(matches!(
            reject(window(Some(0), Some(0.0), Some(1.0))),
            FeatureProblem::WindowSize { .. }
        ));
        assert!(matches!(
            reject(window(Some(5000), Some(0.0), Some(1.0))),
            FeatureProblem::WindowSize { .. }
        ));
        assert!(matches!(
            reject(window(Some(3), Some(0.0), Some(0.0))),
            FeatureProblem::Normalization { .. }
        ));
        assert!(matches!(
            reject(window(Some(3), Some(f64::NAN), Some(1.0))),
            FeatureProblem::Normalization { .. }
        ));
        let foreign = FeatureDef { over: Some(2), ..FeatureDef::window("a.b", 3, 0.0, 1.0) };
        assert!(matches!(reject(foreign), FeatureProblem::ForeignField { .. }));
        let short = FeatureDef::summary("a.b", 1, &[Statistic::Last], &[(0.0, 1.0)]);
        assert!(matches!(reject(short), FeatureProblem::WindowSize { .. }));
        let repeated =
            FeatureDef::summary("a.b", 4, &[Statistic::Last, Statistic::Last], &[(0.0, 1.0); 2]);
        assert!(matches!(reject(repeated), FeatureProblem::Repeated { .. }));
        let uneven =
            FeatureDef::summary("a.b", 4, &[Statistic::Last, Statistic::Mean], &[(0.0, 1.0)]);
        assert!(matches!(reject(uneven), FeatureProblem::NormalizationCount { .. }));
        assert!(matches!(
            reject(FeatureDef::calendar(&[])),
            FeatureProblem::NothingRequested { .. }
        ));
        assert!(matches!(
            reject(FeatureDef::calendar(&[Period::Hour, Period::Hour])),
            FeatureProblem::Repeated { .. }
        ));
        let named =
            FeatureDef { series: "a.b".to_owned(), ..FeatureDef::calendar(&[Period::Hour]) };
        assert!(matches!(reject(named), FeatureProblem::ForeignField { .. }));
    }

    #[test]
    fn the_output_size_is_bounded() {
        let wide = FeatureDef::window("a.b", 4096, 0.0, 1.0);
        let defs = vec![wide; 17];
        assert!(matches!(FeatureSet::new(defs).unwrap_err(), FeatureProblem::OutputSize { .. }));
        let many = vec![FeatureDef::window("a.b", 1, 0.0, 1.0); 257];
        assert!(matches!(
            FeatureSet::new(many).unwrap_err(),
            FeatureProblem::TooManyFeatures { .. }
        ));
    }

    #[test]
    fn an_input_spec_becomes_window_features_with_the_same_layout() {
        let spec = InputSpec {
            window: 3,
            features: vec![Feature {
                series: "a.b".to_owned(),
                labels: BTreeMap::from([("resource".to_owned(), "memory".to_owned())]),
                mean: 10.0,
                std: 4.0,
            }],
            interval_ms: None,
        };
        let set = FeatureSet::from_input_spec(&spec).unwrap();
        assert_eq!(set.output_len(), spec.input_len());
        assert_eq!(set.defs()[0].labels["resource"], "memory");
        let raw = [8.0, 10.0, 14.0];
        let extracted = set.extract(&[Reading::Ready(&raw)], None).unwrap();
        let direct: Vec<f32> = raw.iter().map(|value| spec.features[0].normalize(*value)).collect();
        assert_eq!(extracted.values, direct);
    }
}
