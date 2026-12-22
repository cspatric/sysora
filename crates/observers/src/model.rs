use std::borrow::Cow;

use sysora_models::{
    Calibration, FeatureProblem, FeatureSet, InputProblem, InputSpec, LoadedModel, Missing, Mode,
    Model, OutputSpec, Reading as ModelReading, Thresholds,
};
use sysora_telemetry::{Labels, Metric, Sample, SeriesKey, Unit};
use thiserror::Error;

use crate::episodes::{Episodes, Hysteresis};
use crate::format;
use crate::rule::{Evaluation, Origin, Skip, Span, observe_window};
use crate::{Domain, Observer, Outcome, Output, Severity, Subject, Update};

pub const SCORE_METRIC: Metric = Metric::gauge("model.score", Unit::Ratio);
pub const SHADOW_OBSERVER: &str = "model-shadow";
const MILLIS_PER_SECOND: f64 = 1000.0;

struct Scored {
    values: Vec<f64>,
    spans: Vec<Option<Span>>,
}

#[derive(Debug, Error)]
pub enum ModelObserverError {
    #[error("invalid input specification: {0}")]
    Input(#[from] InputProblem),
    #[error("invalid feature specification: {0}")]
    Features(#[from] FeatureProblem),
    #[error("the thresholds must satisfy 0 < warning <= critical <= 1")]
    Thresholds,
    #[error("the model takes {model} inputs but the specification describes {spec}")]
    InputLength { model: usize, spec: usize },
    #[error("the model produces {0} outputs but a score needs exactly one")]
    OutputLength(usize),
    #[error("the model produces {model} outputs but {outputs} are described")]
    OutputCount { model: usize, outputs: usize },
}

#[derive(Debug)]
struct OutputPlan {
    name: Option<String>,
    thresholds: Option<Thresholds>,
    calibration: Calibration,
    key: SeriesKey,
    labels: Labels,
}

#[derive(Debug)]
pub struct ModelObserver {
    id: String,
    name: String,
    description: String,
    domain: Domain,
    model: Box<dyn Model>,
    plan: FeatureSet,
    keys: Vec<Option<SeriesKey>>,
    outputs: Vec<OutputPlan>,
    mode: Mode,
    episodes: Episodes,
}

impl ModelObserver {
    #[allow(clippy::needless_pass_by_value)]
    pub fn new(
        id: impl Into<String>,
        domain: Domain,
        model: Box<dyn Model>,
        input: InputSpec,
        thresholds: Thresholds,
    ) -> Result<Self, ModelObserverError> {
        input.validate()?;
        if !thresholds.is_valid() {
            return Err(ModelObserverError::Thresholds);
        }
        if model.input_len() != input.input_len() {
            return Err(ModelObserverError::InputLength {
                model: model.input_len(),
                spec: input.input_len(),
            });
        }
        if model.output_len() != 1 {
            return Err(ModelObserverError::OutputLength(model.output_len()));
        }
        let plan = FeatureSet::from_input_spec(&input)?;
        let outputs = vec![OutputSpec {
            name: String::new(),
            thresholds: Some(thresholds),
            calibration: Calibration::Identity,
        }];
        Ok(Self::build(id.into(), domain, model, plan, &outputs, Mode::Active, false))
    }

    pub fn with_plan(
        id: impl Into<String>,
        domain: Domain,
        model: Box<dyn Model>,
        plan: FeatureSet,
        outputs: &[OutputSpec],
        mode: Mode,
    ) -> Result<Self, ModelObserverError> {
        if model.input_len() != plan.output_len() {
            return Err(ModelObserverError::InputLength {
                model: model.input_len(),
                spec: plan.output_len(),
            });
        }
        if model.output_len() != outputs.len() {
            return Err(ModelObserverError::OutputCount {
                model: model.output_len(),
                outputs: outputs.len(),
            });
        }
        if outputs.iter().any(|output| output.thresholds.is_some_and(|t| !t.is_valid())) {
            return Err(ModelObserverError::Thresholds);
        }
        Ok(Self::build(id.into(), domain, model, plan, outputs, mode, true))
    }

    fn build(
        id: String,
        domain: Domain,
        model: Box<dyn Model>,
        plan: FeatureSet,
        outputs: &[OutputSpec],
        mode: Mode,
        named: bool,
    ) -> Self {
        let keys = plan
            .defs()
            .iter()
            .map(|def| {
                (!def.series.is_empty()).then(|| {
                    SeriesKey::new(
                        Cow::Owned(def.series.clone()),
                        Labels::from_pairs(def.labels.clone()),
                    )
                })
            })
            .collect();
        let outputs = outputs
            .iter()
            .map(|output| {
                let mut pairs = vec![("model", id.clone())];
                if named {
                    pairs.push(("output", output.name.clone()));
                }
                if mode.is_shadow() {
                    pairs.push(("mode", mode.name().to_owned()));
                }
                let labels = Labels::from_pairs(pairs);
                OutputPlan {
                    name: named.then(|| output.name.clone()),
                    thresholds: output.thresholds,
                    calibration: output.calibration.clone(),
                    key: SeriesKey::new(SCORE_METRIC.shared_name(), labels.clone()),
                    labels,
                }
            })
            .collect();
        Self {
            name: format!("model:{id}"),
            description: format!("Model {id} flags abnormal {domain} behavior"),
            id,
            domain,
            model,
            plan,
            keys,
            outputs,
            mode,
            episodes: Episodes::new(Hysteresis::new(2, 3)),
        }
    }

    pub fn from_loaded(loaded: LoadedModel) -> Result<Self, ModelObserverError> {
        let domain = Domain::from_name(&loaded.entry.domain);
        if loaded.entry.features.is_none() && loaded.entry.outputs.is_empty() {
            return Self::new(
                loaded.entry.id,
                domain,
                Box::new(loaded.network),
                loaded.entry.input,
                loaded.entry.thresholds,
            );
        }
        let plan = loaded.entry.feature_set()?;
        Self::with_plan(
            loaded.entry.id,
            domain,
            Box::new(loaded.network),
            plan,
            &loaded.entry.outputs,
            loaded.entry.mode,
        )
    }

    #[must_use]
    pub fn with_hysteresis(mut self, hysteresis: Hysteresis) -> Self {
        self.episodes = Episodes::new(hysteresis);
        self
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    fn score(&self, update: &Update<'_>, output: &mut Output) -> Result<Scored, Skip> {
        let freshness = update.freshness();
        let mut windows = Vec::with_capacity(self.keys.len());
        let mut spans = Vec::with_capacity(self.keys.len());
        for (index, key) in self.keys.iter().enumerate() {
            let need = self.plan.points_needed(index);
            let observed = match key {
                None => Err(Skip::Unavailable),
                Some(key) => match update.store.get(key) {
                    None => Err(Skip::Insufficient),
                    Some(series) => observe_window(series, need, need, freshness).map(|points| {
                        spans.push((index, Span::observed(series, &points)));
                        points.values().collect::<Vec<f64>>()
                    }),
                },
            };
            windows.push(observed);
        }
        let readings: Vec<ModelReading<'_>> = windows
            .iter()
            .enumerate()
            .map(|(index, window)| match window {
                Ok(values) => ModelReading::Ready(values),
                Err(Skip::Insufficient) => {
                    ModelReading::Insufficient { have: 0, need: self.plan.points_needed(index) }
                }
                Err(Skip::Unavailable) => ModelReading::Unavailable,
            })
            .collect();
        #[allow(clippy::cast_precision_loss)]
        let clock = Some(update.at.as_unix_millis() as f64 / MILLIS_PER_SECOND);
        let extraction = match self.plan.extract(&readings, clock) {
            Ok(extraction) => extraction,
            Err(error) => {
                return Err(match error {
                    sysora_models::ExtractError::NotReady { feature, state } => {
                        match (state, windows.get(feature)) {
                            (Missing::Insufficient { .. }, _)
                            | (_, Some(Err(Skip::Insufficient))) => Skip::Insufficient,
                            _ => Skip::Unavailable,
                        }
                    }
                    sysora_models::ExtractError::ReadingCount { .. } => Skip::Unavailable,
                });
            }
        };
        let raw = match self.model.predict(&extraction.values) {
            Ok(values) => values,
            Err(error) => {
                output.fault(format!("model {}: {error}", self.id));
                return Err(Skip::Unavailable);
            }
        };
        if raw.len() != self.outputs.len() {
            return Err(Skip::Unavailable);
        }
        let values = raw
            .iter()
            .zip(&self.outputs)
            .map(|(value, plan)| plan.calibration.apply(f64::from(*value)).clamp(0.0, 1.0))
            .collect();
        let mut by_feature = vec![None; self.keys.len()];
        for (index, span) in spans {
            by_feature[index] = span;
        }
        Ok(Scored { values, spans: by_feature })
    }

    fn severity_of(thresholds: Thresholds, score: f64) -> Option<Severity> {
        if score >= thresholds.critical {
            Some(Severity::Critical)
        } else if score >= thresholds.warning {
            Some(Severity::Warning)
        } else {
            None
        }
    }
}

impl Observer for ModelObserver {
    fn name(&self) -> &str {
        &self.name
    }

    fn observe(&mut self, update: &Update<'_>, output: &mut Output) {
        self.episodes.begin_round();
        let scored = match self.score(update, output) {
            Ok(scored) => scored,
            Err(skip) => {
                for plan in &self.outputs {
                    self.episodes.hold(&plan.key);
                }
                output.record(skip.outcome());
                self.episodes.finish_round();
                return;
            }
        };
        output.record(Outcome::Evaluated);
        let observer = if self.mode.is_shadow() { SHADOW_OBSERVER } else { "model" };
        for (plan, score) in self.outputs.iter().zip(&scored.values) {
            let score = *score;
            output
                .sample(Sample::new(&SCORE_METRIC, score, update.at).labeled(plan.labels.clone()));
            let Some(thresholds) = plan.thresholds else { continue };
            let severity = Self::severity_of(thresholds, score);
            let subject = plan.name.as_deref().map_or_else(String::new, |name| format!("{name} "));
            let evaluation = Evaluation::new(
                severity,
                format!(
                    "{subject}scored {} (warning at {}, critical at {})",
                    format::score(score),
                    format::score(thresholds.warning),
                    format::score(thresholds.critical)
                ),
                &[
                    ("score", score),
                    ("warning", thresholds.warning),
                    ("critical", thresholds.critical),
                ],
            );
            if let Some(transition) = self.episodes.observe(&plan.key, severity) {
                let origin = Origin {
                    observer,
                    rule: &self.id,
                    description: &self.description,
                    domain: self.domain,
                };
                let windows = scored
                    .spans
                    .iter()
                    .zip(&self.keys)
                    .filter_map(|(span, key)| {
                        let key = key.as_ref()?;
                        span.map(|span| span.describe(Subject::of(key)))
                    })
                    .collect();
                output.finding(origin.finding(
                    update.at,
                    &plan.key,
                    transition,
                    evaluation.reading,
                    windows,
                ));
            }
        }
        self.episodes.finish_round();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use sysora_models::{
        Calibration, Feature, FeatureDef, FeatureSet, InputProblem, InputSpec, Mode, Model,
        ModelError, OutputSpec, Thresholds,
    };

    use super::{ModelObserver, ModelObserverError};
    use crate::episodes::Hysteresis;
    use crate::testing::{Harness, STEP_MILLIS};
    use crate::{Domain, Observer, Phase, Severity};

    #[derive(Debug)]
    struct MeanModel {
        inputs: usize,
    }

    impl Model for MeanModel {
        fn input_len(&self) -> usize {
            self.inputs
        }

        fn output_len(&self) -> usize {
            1
        }

        fn memory_bytes(&self) -> usize {
            0
        }

        fn predict(&self, input: &[f32]) -> Result<Vec<f32>, ModelError> {
            let total: f32 = input.iter().sum();
            let count = u16::try_from(input.len()).map_or(1.0, f32::from);
            Ok(vec![total / count])
        }
    }

    #[derive(Debug)]
    struct BrokenModel;

    impl Model for BrokenModel {
        fn input_len(&self) -> usize {
            3
        }

        fn output_len(&self) -> usize {
            1
        }

        fn memory_bytes(&self) -> usize {
            0
        }

        fn predict(&self, _input: &[f32]) -> Result<Vec<f32>, ModelError> {
            Err(ModelError::NonFiniteOutput)
        }
    }

    fn input_spec() -> InputSpec {
        InputSpec {
            window: 3,
            features: vec![Feature {
                series: "pressure.some_avg10".to_owned(),
                labels: BTreeMap::from([("resource".to_owned(), "memory".to_owned())]),
                mean: 0.0,
                std: 1.0,
            }],
            interval_ms: None,
        }
    }

    fn thresholds() -> Thresholds {
        Thresholds { warning: 0.6, critical: 0.9 }
    }

    fn observer(model: Box<dyn Model>) -> ModelObserver {
        ModelObserver::new("nano-memory", Domain::Memory, model, input_spec(), thresholds())
            .unwrap()
            .with_hysteresis(Hysteresis::new(1, 1))
    }

    fn feed(harness: &mut Harness, observer: &mut ModelObserver, value: f64) -> crate::Output {
        harness.feed("pressure.some_avg10", &[("resource", "memory")], value);
        let output = harness.observe(observer);
        harness.tick();
        output
    }

    #[test]
    fn waits_until_every_feature_has_a_full_window() {
        let mut harness = Harness::new();
        let mut observer = observer(Box::new(MeanModel { inputs: 3 }));
        assert_eq!(feed(&mut harness, &mut observer, 0.1).samples().len(), 0);
        assert_eq!(feed(&mut harness, &mut observer, 0.1).samples().len(), 0);
        assert_eq!(feed(&mut harness, &mut observer, 0.1).samples().len(), 1);
    }

    #[test]
    fn a_raised_score_names_the_window_of_every_input_series() {
        let feature = |resource: &str| Feature {
            series: "pressure.some_avg10".to_owned(),
            labels: BTreeMap::from([("resource".to_owned(), resource.to_owned())]),
            mean: 0.0,
            std: 1.0,
        };
        let spec = InputSpec {
            window: 3,
            features: vec![feature("memory"), feature("cpu")],
            interval_ms: None,
        };
        let mut observer = ModelObserver::new(
            "nano-memory",
            Domain::Memory,
            Box::new(MeanModel { inputs: 6 }),
            spec,
            thresholds(),
        )
        .unwrap()
        .with_hysteresis(Hysteresis::new(1, 1));
        let mut harness = Harness::new();
        let mut findings = Vec::new();
        for _ in 0..3 {
            harness.feed("pressure.some_avg10", &[("resource", "memory")], 1.0);
            harness.feed("pressure.some_avg10", &[("resource", "cpu")], 1.0);
            findings.extend(harness.observe(&mut observer).into_parts().0);
            harness.tick();
        }
        assert_eq!(findings.len(), 1);
        let finding = &findings[0];
        assert_eq!(finding.subject.metric, "model.score");
        let resources: Vec<&str> = finding
            .windows
            .iter()
            .map(|window| window.subject.labels["resource"].as_str())
            .collect();
        assert_eq!(resources, ["memory", "cpu"]);
        for window in &finding.windows {
            assert_eq!(window.subject.metric, "pressure.some_avg10");
            assert_eq!(window.points, 3);
            assert_eq!(window.to, finding.at);
            assert_eq!(window.from.as_unix_millis(), finding.at.as_unix_millis() - 2 * STEP_MILLIS);
        }
    }

    #[test]
    fn a_missing_window_is_counted_and_a_stale_one_holds_the_incident() {
        let mut harness = Harness::new();
        let mut observer = observer(Box::new(MeanModel { inputs: 3 }));
        let early = feed(&mut harness, &mut observer, 1.0);
        assert_eq!(early.outcomes().insufficient, 1);
        feed(&mut harness, &mut observer, 1.0);
        let raised = feed(&mut harness, &mut observer, 1.0);
        assert_eq!(raised.findings().len(), 1);
        assert_eq!(raised.outcomes().evaluated, 1);
        for _ in 0..5 {
            let output = harness.observe(&mut observer);
            harness.tick();
            assert_eq!(output.findings().len(), 0);
            assert_eq!(output.samples().len(), 0);
            assert_eq!(output.outcomes().unavailable, 1);
        }
        let cleared: Vec<_> =
            (0..3).flat_map(|_| feed(&mut harness, &mut observer, 0.0).into_parts().0).collect();
        assert!(cleared.iter().all(|finding| finding.phase != Phase::Raised));
        assert_eq!(cleared.last().map(|finding| finding.phase), Some(Phase::Cleared));
    }

    #[test]
    fn a_failing_model_is_counted_as_unavailable() {
        let mut harness = Harness::new();
        let mut observer = observer(Box::new(BrokenModel));
        feed(&mut harness, &mut observer, 0.5);
        feed(&mut harness, &mut observer, 0.5);
        let output = feed(&mut harness, &mut observer, 0.5);
        assert_eq!(output.outcomes().unavailable, 1);
        assert_eq!(output.outcomes().evaluated, 0);
    }

    #[test]
    fn publishes_the_score_as_a_labeled_sample() {
        let mut harness = Harness::new();
        let mut observer = observer(Box::new(MeanModel { inputs: 3 }));
        feed(&mut harness, &mut observer, 0.3);
        feed(&mut harness, &mut observer, 0.3);
        let output = feed(&mut harness, &mut observer, 0.3);
        let sample = &output.samples()[0];
        assert_eq!(sample.metric.name(), "model.score");
        assert_eq!(sample.labels.get("model"), Some("nano-memory"));
        assert!((sample.value - 0.3).abs() < 1e-6);
        assert_eq!(output.findings().len(), 0);
    }

    #[test]
    fn raises_escalates_and_clears_as_the_score_moves() {
        let mut harness = Harness::new();
        let mut observer = observer(Box::new(MeanModel { inputs: 3 }));
        let mut phases = Vec::new();
        for value in [0.0, 0.0, 0.7, 0.7, 0.7, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0] {
            for finding in feed(&mut harness, &mut observer, value).into_parts().0 {
                phases.push((finding.phase, finding.severity));
            }
        }
        assert_eq!(
            phases,
            [
                (Phase::Raised, Severity::Warning),
                (Phase::Updated, Severity::Critical),
                (Phase::Updated, Severity::Warning),
                (Phase::Cleared, Severity::Warning),
            ]
        );
    }

    #[test]
    fn findings_name_the_model_and_carry_the_score() {
        let mut harness = Harness::new();
        let mut observer = observer(Box::new(MeanModel { inputs: 3 }));
        let mut raised = None;
        for value in [1.0, 1.0, 1.0] {
            raised = feed(&mut harness, &mut observer, value).into_parts().0.pop().or(raised);
        }
        let finding = raised.unwrap();
        assert_eq!(finding.observer, "model");
        assert_eq!(finding.rule, "nano-memory");
        assert_eq!(finding.domain, Domain::Memory);
        assert_eq!(finding.subject.metric, "model.score");
        assert_eq!(finding.subject.labels["model"], "nano-memory");
        assert!((finding.evidence["score"] - 1.0).abs() < 1e-6);
        assert!(finding.summary.starts_with("Model nano-memory flags abnormal memory behavior"));
    }

    #[test]
    fn summaries_tell_close_thresholds_apart() {
        let mut harness = Harness::new();
        let mut observer = ModelObserver::new(
            "nano-memory",
            Domain::Memory,
            Box::new(MeanModel { inputs: 3 }),
            input_spec(),
            Thresholds { warning: 0.99, critical: 0.995 },
        )
        .unwrap()
        .with_hysteresis(Hysteresis::new(1, 1));
        let mut raised = None;
        for value in [0.9972, 0.9972, 0.9972] {
            raised = feed(&mut harness, &mut observer, value).into_parts().0.pop().or(raised);
        }
        let finding = raised.unwrap();
        assert_eq!(finding.severity, Severity::Critical);
        assert!(
            finding.summary.ends_with("scored 0.997 (warning at 0.99, critical at 0.995)"),
            "{}",
            finding.summary
        );
    }

    #[test]
    fn a_failing_model_reports_a_fault_instead_of_a_finding() {
        let mut harness = Harness::new();
        let mut observer = observer(Box::new(BrokenModel));
        feed(&mut harness, &mut observer, 0.5);
        feed(&mut harness, &mut observer, 0.5);
        let output = feed(&mut harness, &mut observer, 0.5);
        assert_eq!(output.findings().len(), 0);
        assert_eq!(output.samples().len(), 0);
        assert_eq!(output.faults().len(), 1);
        assert!(output.faults()[0].starts_with("model nano-memory"));
    }

    #[test]
    fn the_observer_is_named_after_its_model() {
        let observer = observer(Box::new(MeanModel { inputs: 3 }));
        assert_eq!(observer.name(), "model:nano-memory");
        assert_eq!(observer.id(), "nano-memory");
    }

    #[test]
    fn construction_rejects_inconsistent_models() {
        let wrong_length = ModelObserver::new(
            "m",
            Domain::Memory,
            Box::new(MeanModel { inputs: 5 }),
            input_spec(),
            thresholds(),
        );
        assert!(matches!(wrong_length, Err(ModelObserverError::InputLength { model: 5, spec: 3 })));

        let bad_thresholds = ModelObserver::new(
            "m",
            Domain::Memory,
            Box::new(MeanModel { inputs: 3 }),
            input_spec(),
            Thresholds { warning: 0.9, critical: 0.1 },
        );
        assert!(matches!(bad_thresholds, Err(ModelObserverError::Thresholds)));

        let mut spec = input_spec();
        spec.window = 0;
        let bad_input = ModelObserver::new(
            "m",
            Domain::Memory,
            Box::new(MeanModel { inputs: 0 }),
            spec,
            thresholds(),
        );
        assert!(matches!(bad_input, Err(ModelObserverError::Input(InputProblem::EmptyWindow))));
    }

    #[derive(Debug)]
    struct TwoOutputs;

    impl Model for TwoOutputs {
        fn input_len(&self) -> usize {
            3
        }

        fn output_len(&self) -> usize {
            2
        }

        fn memory_bytes(&self) -> usize {
            0
        }

        fn predict(&self, input: &[f32]) -> Result<Vec<f32>, ModelError> {
            let mean = input.iter().sum::<f32>() / 3.0;
            Ok(vec![mean, 1.0 - mean])
        }
    }

    fn outputs() -> Vec<OutputSpec> {
        vec![
            OutputSpec {
                name: "high".to_owned(),
                thresholds: Some(Thresholds { warning: 0.6, critical: 0.9 }),
                calibration: Calibration::Identity,
            },
            OutputSpec {
                name: "low".to_owned(),
                thresholds: None,
                calibration: Calibration::Logistic { center: 0.5, scale: 0.1 },
            },
        ]
    }

    fn plan() -> FeatureSet {
        FeatureSet::new(vec![
            FeatureDef::window("pressure.some_avg10", 3, 0.0, 1.0).labeled("resource", "memory"),
        ])
        .unwrap()
    }

    fn two_output_observer(mode: Mode) -> ModelObserver {
        ModelObserver::with_plan(
            "gru-memory",
            Domain::Memory,
            Box::new(TwoOutputs),
            plan(),
            &outputs(),
            mode,
        )
        .unwrap()
        .with_hysteresis(Hysteresis::new(1, 1))
    }

    fn drive(observer: &mut ModelObserver, value: f64) -> crate::Output {
        let mut harness = Harness::new();
        let mut last = crate::Output::new();
        for _ in 0..3 {
            last = feed(&mut harness, observer, value);
        }
        last
    }

    #[test]
    fn every_named_output_publishes_its_own_calibrated_score() {
        let mut observer = two_output_observer(Mode::Active);
        let output = drive(&mut observer, 0.8);
        let scores: Vec<(String, f64)> = output
            .samples()
            .iter()
            .map(|sample| {
                let key = sample.key();
                (key.labels().get("output").unwrap().to_owned(), sample.value)
            })
            .collect();
        assert_eq!(scores.len(), 2);
        assert_eq!(scores[0].0, "high");
        assert!((scores[0].1 - 0.8).abs() < 1e-6);
        let expected_low = 1.0 / (1.0 + (-(0.2_f64 - 0.5) / 0.1).exp());
        assert!((scores[1].1 - expected_low).abs() < 1e-4);
    }

    #[test]
    fn only_outputs_with_thresholds_raise_findings() {
        let mut observer = two_output_observer(Mode::Active);
        let findings = drive(&mut observer, 0.8).into_parts().0;
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].observer, "model");
        assert_eq!(findings[0].severity, Severity::Warning);
    }

    #[test]
    fn a_shadow_model_scores_but_its_findings_carry_the_shadow_observer() {
        let mut observer = two_output_observer(Mode::Shadow);
        assert_eq!(observer.mode(), Mode::Shadow);
        let output = drive(&mut observer, 0.8);
        assert_eq!(output.samples().len(), 2);
        assert_eq!(output.samples()[0].key().labels().get("mode"), Some("shadow"));
        let findings = output.into_parts().0;
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].observer, super::SHADOW_OBSERVER);
        assert_eq!(findings[0].rule, "gru-memory");
    }

    #[test]
    fn a_plan_whose_width_disagrees_with_the_model_is_refused() {
        let wide = FeatureSet::new(vec![FeatureDef::window("a.b", 5, 0.0, 1.0)]).unwrap();
        let error = ModelObserver::with_plan(
            "m",
            Domain::Memory,
            Box::new(TwoOutputs),
            wide,
            &outputs(),
            Mode::Active,
        )
        .unwrap_err();
        assert!(matches!(error, ModelObserverError::InputLength { model: 3, spec: 5 }));
        let error = ModelObserver::with_plan(
            "m",
            Domain::Memory,
            Box::new(TwoOutputs),
            plan(),
            &outputs()[..1],
            Mode::Active,
        )
        .unwrap_err();
        assert!(matches!(error, ModelObserverError::OutputCount { model: 2, outputs: 1 }));
    }
}
