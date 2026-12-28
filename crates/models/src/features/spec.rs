use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::FeatureProblem;

pub const SPEC_ID: &str = "sysora.features";
pub const SPEC_VERSION: u32 = 1;
pub const CLIP: f64 = 10.0;
pub const MAX_POINTS: usize = 4096;
pub const MAX_FEATURES: usize = 256;
pub const MAX_OUTPUT: usize = 65_536;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Window,
    Delta,
    Summary,
    Calendar,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Window => "window",
            Self::Delta => "delta",
            Self::Summary => "summary",
            Self::Calendar => "calendar",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Statistic {
    Last,
    Mean,
    Std,
    Min,
    Max,
    Slope,
    Change,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Period {
    Hour,
    Weekday,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeatureDef {
    pub kind: Kind,
    #[serde(default)]
    pub series: String,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub window: Option<usize>,
    #[serde(default)]
    pub over: Option<usize>,
    #[serde(default)]
    pub mean: Option<f64>,
    #[serde(default)]
    pub std: Option<f64>,
    #[serde(default)]
    pub stats: Vec<Statistic>,
    #[serde(default)]
    pub means: Vec<f64>,
    #[serde(default)]
    pub stds: Vec<f64>,
    #[serde(default)]
    pub periods: Vec<Period>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Shape {
    Window { window: usize, scale: Scale },
    Delta { window: usize, scale: Scale },
    Summary { over: usize, stats: Vec<Statistic>, scales: Vec<Scale> },
    Calendar { periods: Vec<Period> },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Scale {
    mean: f64,
    std: f64,
}

impl Scale {
    pub(crate) fn apply(self, raw: f64) -> f32 {
        narrow(((raw - self.mean) / self.std).clamp(-CLIP, CLIP))
    }
}

impl Shape {
    pub(crate) fn width(&self) -> usize {
        match self {
            Self::Window { window, .. } | Self::Delta { window, .. } => *window,
            Self::Summary { stats, .. } => stats.len(),
            Self::Calendar { periods } => periods.len() * 2,
        }
    }

    pub(crate) fn points_needed(&self) -> usize {
        match self {
            Self::Window { window, .. } => *window,
            Self::Delta { window, .. } => window + 1,
            Self::Summary { over, .. } => *over,
            Self::Calendar { .. } => 0,
        }
    }
}

impl FeatureDef {
    pub fn window(series: &str, window: usize, mean: f64, std: f64) -> Self {
        Self {
            window: Some(window),
            mean: Some(mean),
            std: Some(std),
            ..Self::empty(Kind::Window, series)
        }
    }

    pub fn delta(series: &str, window: usize, mean: f64, std: f64) -> Self {
        Self { kind: Kind::Delta, ..Self::window(series, window, mean, std) }
    }

    pub fn summary(series: &str, over: usize, stats: &[Statistic], scales: &[(f64, f64)]) -> Self {
        Self {
            over: Some(over),
            stats: stats.to_vec(),
            means: scales.iter().map(|(mean, _)| *mean).collect(),
            stds: scales.iter().map(|(_, std)| *std).collect(),
            ..Self::empty(Kind::Summary, series)
        }
    }

    pub fn calendar(periods: &[Period]) -> Self {
        Self { periods: periods.to_vec(), ..Self::empty(Kind::Calendar, "") }
    }

    #[must_use]
    pub fn labeled(mut self, key: &str, value: &str) -> Self {
        self.labels.insert(key.to_owned(), value.to_owned());
        self
    }

    #[must_use]
    pub fn optional(mut self) -> Self {
        self.optional = true;
        self
    }

    fn empty(kind: Kind, series: &str) -> Self {
        Self {
            kind,
            series: series.to_owned(),
            labels: BTreeMap::new(),
            optional: false,
            window: None,
            over: None,
            mean: None,
            std: None,
            stats: Vec::new(),
            means: Vec::new(),
            stds: Vec::new(),
            periods: Vec::new(),
        }
    }

    pub(crate) fn compile(&self, index: usize) -> Result<Shape, FeatureProblem> {
        let kind = self.kind.name();
        if self.kind != Kind::Calendar && self.series.trim().is_empty() {
            return Err(FeatureProblem::EmptySeries { index });
        }
        match self.kind {
            Kind::Window | Kind::Delta => {
                self.forbid(index, "over", self.over.is_some())?;
                self.forbid(index, "stats", !self.stats.is_empty())?;
                self.forbid(index, "means", !self.means.is_empty())?;
                self.forbid(index, "stds", !self.stds.is_empty())?;
                self.forbid(index, "periods", !self.periods.is_empty())?;
                let window = self.window.ok_or(FeatureProblem::MissingField {
                    index,
                    kind,
                    field: "window",
                })?;
                check_points(index, window)?;
                let scale = scale_of(index, kind, self.mean, self.std)?;
                Ok(if self.kind == Kind::Window {
                    Shape::Window { window, scale }
                } else {
                    Shape::Delta { window, scale }
                })
            }
            Kind::Summary => {
                self.forbid(index, "window", self.window.is_some())?;
                self.forbid(index, "mean", self.mean.is_some())?;
                self.forbid(index, "std", self.std.is_some())?;
                self.forbid(index, "periods", !self.periods.is_empty())?;
                let over =
                    self.over.ok_or(FeatureProblem::MissingField { index, kind, field: "over" })?;
                check_points(index, over)?;
                if over < 2 {
                    return Err(FeatureProblem::WindowSize {
                        index,
                        window: over,
                        limit: MAX_POINTS,
                    });
                }
                if self.stats.is_empty() {
                    return Err(FeatureProblem::NothingRequested { index });
                }
                if has_repeats(&self.stats) {
                    return Err(FeatureProblem::Repeated { index });
                }
                for actual in [self.means.len(), self.stds.len()] {
                    if actual != self.stats.len() {
                        return Err(FeatureProblem::NormalizationCount {
                            index,
                            expected: self.stats.len(),
                            actual,
                        });
                    }
                }
                let scales = self
                    .means
                    .iter()
                    .zip(&self.stds)
                    .map(|(mean, std)| scale_of(index, kind, Some(*mean), Some(*std)))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Shape::Summary { over, stats: self.stats.clone(), scales })
            }
            Kind::Calendar => {
                self.forbid(index, "series", !self.series.is_empty())?;
                self.forbid(index, "window", self.window.is_some())?;
                self.forbid(index, "over", self.over.is_some())?;
                self.forbid(index, "mean", self.mean.is_some())?;
                self.forbid(index, "std", self.std.is_some())?;
                self.forbid(index, "stats", !self.stats.is_empty())?;
                self.forbid(index, "means", !self.means.is_empty())?;
                self.forbid(index, "stds", !self.stds.is_empty())?;
                self.forbid(index, "labels", !self.labels.is_empty())?;
                if self.periods.is_empty() {
                    return Err(FeatureProblem::NothingRequested { index });
                }
                if has_repeats(&self.periods) {
                    return Err(FeatureProblem::Repeated { index });
                }
                Ok(Shape::Calendar { periods: self.periods.clone() })
            }
        }
    }

    fn forbid(
        &self,
        index: usize,
        field: &'static str,
        present: bool,
    ) -> Result<(), FeatureProblem> {
        if present {
            return Err(FeatureProblem::ForeignField { index, kind: self.kind.name(), field });
        }
        Ok(())
    }
}

fn check_points(index: usize, window: usize) -> Result<(), FeatureProblem> {
    if window == 0 || window > MAX_POINTS {
        return Err(FeatureProblem::WindowSize { index, window, limit: MAX_POINTS });
    }
    Ok(())
}

fn scale_of(
    index: usize,
    kind: &'static str,
    mean: Option<f64>,
    std: Option<f64>,
) -> Result<Scale, FeatureProblem> {
    let mean = mean.ok_or(FeatureProblem::MissingField { index, kind, field: "mean" })?;
    let std = std.ok_or(FeatureProblem::MissingField { index, kind, field: "std" })?;
    if !mean.is_finite() || !std.is_finite() || std <= 0.0 {
        return Err(FeatureProblem::Normalization { index });
    }
    Ok(Scale { mean, std })
}

fn has_repeats<T: PartialEq>(items: &[T]) -> bool {
    items.iter().enumerate().any(|(index, item)| items[..index].contains(item))
}

#[allow(clippy::cast_possible_truncation)]
fn narrow(value: f64) -> f32 {
    value as f32
}
