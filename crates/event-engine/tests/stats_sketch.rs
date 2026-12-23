#![allow(
    clippy::unwrap_used,
    clippy::print_stdout,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]

use sysora_event_engine::{
    MAX_BUCKETS, MIN_VALUE, QuantileSketch, SketchInsert, SketchState, StatsError,
};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    #[allow(clippy::cast_precision_loss)]
    fn unit(&mut self) -> f64 {
        ((self.next() >> 11) as f64 + 0.5) / (1_u64 << 53) as f64
    }

    fn normal(&mut self) -> f64 {
        let (a, b) = (self.unit(), self.unit());
        (-2.0 * a.ln()).sqrt() * (std::f64::consts::TAU * b).cos()
    }
}

fn exact(sorted: &[f64], q: f64) -> f64 {
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let rank = (q * (sorted.len() - 1) as f64).floor() as usize;
    sorted[rank]
}

const QUANTILES: [f64; 13] =
    [0.0, 0.001, 0.01, 0.05, 0.1, 0.25, 0.5, 0.75, 0.9, 0.95, 0.99, 0.999, 1.0];

fn check(name: &str, values: &[f64], relative_error: f64, max_buckets: usize) -> QuantileSketch {
    let mut sketch = QuantileSketch::new(relative_error, max_buckets).unwrap();
    for value in values {
        assert_eq!(sketch.insert(*value), SketchInsert::Accepted);
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    assert_eq!(sketch.count(), values.len() as u64, "{name}");
    assert_eq!(sketch.min(), sorted.first().copied(), "{name}");
    assert_eq!(sketch.max(), sorted.last().copied(), "{name}");
    for q in QUANTILES {
        if !sketch.guaranteed(q) {
            assert!(q < 0.5, "{name} q={q} lost its guarantee");
            assert!(relative_error < 0.01, "{name} q={q} lost its guarantee");
            continue;
        }
        let truth = exact(&sorted, q);
        let estimate = sketch.quantile(q).unwrap();
        let allowed = relative_error * truth.abs() * (1.0 + 1e-9) + MIN_VALUE;
        assert!(
            (estimate - truth).abs() <= allowed,
            "{name} q={q}: estimate {estimate}, exact {truth}, allowed {allowed}"
        );
    }
    sketch
}

fn corpora(rng: &mut Rng, size: usize) -> Vec<(&'static str, Vec<f64>)> {
    let uniform = (0..size).map(|_| rng.unit() * 1_000.0).collect();
    let unit_scores = (0..size).map(|_| rng.unit()).collect();
    let lognormal = (0..size).map(|_| (rng.normal() * 2.0).exp()).collect();
    let heavy = (0..size).map(|_| rng.unit().powf(-1.0 / 1.2)).collect();
    let constant = vec![0.375; size];
    let bimodal =
        (0..size)
            .map(|_| {
                if rng.unit() < 0.7 {
                    5.0 + rng.normal() * 0.2
                } else {
                    900.0 + rng.normal() * 30.0
                }
            })
            .collect();
    let signed = (0..size).map(|_| rng.normal() * 50.0).collect();
    let with_zeros =
        (0..size).map(|_| if rng.unit() < 0.4 { 0.0 } else { rng.unit() * 10.0 }).collect();
    vec![
        ("uniform", uniform),
        ("unit scores", unit_scores),
        ("log-normal", lognormal),
        ("heavy tailed", heavy),
        ("constant", constant),
        ("bimodal", bimodal),
        ("signed", signed),
        ("zeros", with_zeros),
    ]
}

#[test]
fn the_stated_error_holds_on_every_corpus_and_accuracy() {
    let mut rng = Rng(1);
    for relative_error in [0.001, 0.01, 0.05, 0.1] {
        for (name, values) in corpora(&mut rng, 20_000) {
            check(name, &values, relative_error, 4_096);
        }
    }
}

#[test]
fn tiny_samples_are_exact_at_the_extremes_and_within_the_bound_elsewhere() {
    let mut rng = Rng(2);
    for size in 1..=12 {
        for (name, values) in corpora(&mut rng, size) {
            check(name, &values, 0.01, 2_048);
        }
    }
}

#[test]
fn a_constant_series_answers_with_the_constant() {
    let sketch = check("constant", &vec![42.5; 1_000], 0.01, 2_048);
    for q in QUANTILES {
        assert!((sketch.quantile(q).unwrap() - 42.5).abs() < 1e-12);
    }
    assert_eq!(sketch.bucket_count(), 1);
}

#[test]
fn randomized_corpora_hold_the_bound() {
    let mut rng = Rng(3);
    for round in 0..60 {
        let size = 1 + (rng.next() % 3_000) as usize;
        let scale = 10_f64.powi((rng.next() % 12) as i32 - 6);
        let skew = 0.2 + rng.unit() * 2.5;
        let values: Vec<f64> = (0..size).map(|_| scale * (rng.normal() * skew).exp()).collect();
        check(&format!("random {round}"), &values, 0.01, 2_048);
    }
}

#[test]
fn zero_and_tiny_values_share_the_zero_bucket() {
    let mut sketch = QuantileSketch::with_defaults();
    for value in [0.0, 1e-12, -1e-12, 5.0, -5.0] {
        sketch.insert(value);
    }
    assert_eq!(sketch.bucket_count(), 3);
    assert_eq!(sketch.quantile(0.5), Some(0.0));
    assert_eq!(sketch.min(), Some(-5.0));
    assert_eq!(sketch.max(), Some(5.0));
}

#[test]
fn non_finite_values_are_refused_and_change_nothing() {
    let mut sketch = QuantileSketch::with_defaults();
    sketch.insert(1.0);
    let before = sketch.clone();
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(sketch.insert(bad), SketchInsert::NotFinite);
    }
    assert_eq!(sketch, before);
}

#[test]
fn an_empty_sketch_and_a_bad_quantile_have_no_answer() {
    let mut sketch = QuantileSketch::with_defaults();
    assert_eq!(sketch.quantile(0.5), None);
    assert_eq!(sketch.min(), None);
    sketch.insert(1.0);
    for q in [-0.1, 1.1, f64::NAN] {
        assert_eq!(sketch.quantile(q), None);
    }
}

fn split_and_merge(values: &[f64], cut: usize, relative_error: f64, max_buckets: usize) {
    let mut whole = QuantileSketch::new(relative_error, max_buckets).unwrap();
    let mut left = QuantileSketch::new(relative_error, max_buckets).unwrap();
    let mut right = QuantileSketch::new(relative_error, max_buckets).unwrap();
    for (index, value) in values.iter().enumerate() {
        whole.insert(*value);
        if index < cut {
            left.insert(*value)
        } else {
            right.insert(*value)
        };
    }
    left.merge(&right).unwrap();
    assert_eq!(left, whole, "cut {cut} of {}", values.len());
}

#[test]
fn the_merge_of_two_sketches_is_the_sketch_of_the_concatenation() {
    let mut rng = Rng(4);
    for (_, values) in corpora(&mut rng, 3_000) {
        for cut in [0, 1, 1_500, 2_999, 3_000] {
            split_and_merge(&values, cut, 0.01, 2_048);
        }
    }
}

#[test]
fn the_merge_is_still_exact_when_buckets_collapse() {
    let mut rng = Rng(5);
    for round in 0..40 {
        let size = 50 + (rng.next() % 2_000) as usize;
        let max_buckets = 2 + (rng.next() % 30) as usize;
        let values: Vec<f64> = (0..size).map(|_| (rng.normal() * 3.0).exp()).collect();
        let cut = (rng.next() as usize) % (size + 1);
        split_and_merge(&values, cut, 0.01, max_buckets);
        let _ = round;
    }
}

#[test]
fn a_collapse_keeps_the_upper_quantiles_within_the_bound() {
    let mut rng = Rng(6);
    let values: Vec<f64> = (0..30_000).map(|_| (rng.normal() * 3.0).exp()).collect();
    let mut sketch = QuantileSketch::new(0.01, 400).unwrap();
    for value in &values {
        sketch.insert(*value);
    }
    assert!(sketch.has_collapsed());
    assert!(sketch.bucket_count() <= 400);
    let mut sorted = values.clone();
    sorted.sort_by(f64::total_cmp);
    for q in [0.5, 0.75, 0.9, 0.99, 0.999, 1.0] {
        if sketch.guaranteed(q) {
            let truth = exact(&sorted, q);
            let estimate = sketch.quantile(q).unwrap();
            assert!((estimate - truth).abs() <= 0.01 * truth * (1.0 + 1e-9), "q={q}");
        }
    }
    assert!(sketch.guaranteed(0.99));
    assert!(!sketch.guaranteed(0.01));
}

#[test]
fn sketches_with_different_accuracy_do_not_merge() {
    let mut a = QuantileSketch::new(0.01, 100).unwrap();
    let b = QuantileSketch::new(0.02, 100).unwrap();
    assert_eq!(a.merge(&b), Err(StatsError::Incompatible));
}

#[test]
fn merging_an_empty_sketch_changes_nothing() {
    let mut a = QuantileSketch::with_defaults();
    a.insert(3.0);
    let before = a.clone();
    a.merge(&QuantileSketch::with_defaults()).unwrap();
    assert_eq!(a, before);
    let mut empty = QuantileSketch::with_defaults();
    empty.merge(&a).unwrap();
    assert_eq!(empty, a);
}

#[test]
fn the_number_of_buckets_never_exceeds_the_bound() {
    let mut rng = Rng(7);
    let mut sketch = QuantileSketch::new(0.001, 100).unwrap();
    for _ in 0..50_000 {
        sketch.insert(rng.normal() * 10_f64.powi((rng.next() % 30) as i32 - 15));
        assert!(sketch.bucket_count() <= 100);
    }
}

#[test]
fn the_state_round_trips_through_json() {
    let mut rng = Rng(8);
    let mut sketch = QuantileSketch::new(0.01, 40).unwrap();
    for _ in 0..5_000 {
        sketch.insert((rng.normal() * 2.0).exp() - 1.0);
    }
    let text = serde_json::to_string(&sketch).unwrap();
    let back: QuantileSketch = serde_json::from_str(&text).unwrap();
    let (a, b) = (back.state(), sketch.state());
    assert_eq!((a.buckets, a.count, a.collapsed_key), (b.buckets, b.count, b.collapsed_key));
    assert!((a.min - b.min).abs() <= 1e-12 * b.min.abs());
    assert!((a.max - b.max).abs() <= 1e-12 * b.max.abs());
    let state: SketchState = serde_json::from_str(&text).unwrap();
    assert_eq!(state.version, 1);
    let empty = serde_json::to_string(&QuantileSketch::with_defaults()).unwrap();
    assert_eq!(
        serde_json::from_str::<QuantileSketch>(&empty).unwrap(),
        QuantileSketch::with_defaults()
    );
}

fn state_with(edit: impl FnOnce(&mut serde_json::Value)) -> String {
    let mut sketch = QuantileSketch::with_defaults();
    for value in [1.0, 2.0, 3.0, 50.0] {
        sketch.insert(value);
    }
    let mut value = serde_json::to_value(&sketch).unwrap();
    edit(&mut value);
    value.to_string()
}

#[test]
fn hostile_state_is_refused() {
    let cases: Vec<(&str, String)> = vec![
        ("version", state_with(|v| v["version"] = 9.into())),
        ("error too small", state_with(|v| v["relative_error"] = 0.0.into())),
        ("error too large", state_with(|v| v["relative_error"] = 0.9.into())),
        ("max_buckets zero", state_with(|v| v["max_buckets"] = 0.into())),
        ("max_buckets huge", state_with(|v| v["max_buckets"] = 4_000_000_000_u64.into())),
        ("count mismatch", state_with(|v| v["count"] = 7.into())),
        ("count overflow", state_with(|v| v["buckets"][0][1] = u64::MAX.into())),
        ("zero bucket", state_with(|v| v["buckets"][0][1] = 0.into())),
        ("unordered", state_with(|v| v["buckets"].as_array_mut().unwrap().reverse())),
        ("key out of range", state_with(|v| v["buckets"][0][0] = 2_000_000_000.into())),
        ("min above max", state_with(|v| v["min"] = 1e6.into())),
        ("max not in last bucket", state_with(|v| v["max"] = 1.0.into())),
        ("collapsed key unknown", state_with(|v| v["collapsed_key"] = 5.into())),
        ("unknown field", state_with(|v| v["extra"] = 1.into())),
        ("wrong type", state_with(|v| v["buckets"] = "many".into())),
        ("more buckets than declared", state_with(|v| v["max_buckets"] = 2.into())),
    ];
    for (name, text) in cases {
        assert!(serde_json::from_str::<QuantileSketch>(&text).is_err(), "{name}: {text}");
    }
}

#[test]
fn a_state_with_too_many_buckets_is_refused_while_it_is_read() {
    let buckets: Vec<String> =
        (0..MAX_BUCKETS + 10).map(|i| format!("[{},1]", 1_048_576 + i)).collect();
    let text = format!(
        r#"{{"version":1,"relative_error":0.01,"max_buckets":4096,"count":1,"min":1,"max":1,"collapsed_key":null,"buckets":[{}]}}"#,
        buckets.join(",")
    );
    let error = serde_json::from_str::<QuantileSketch>(&text).unwrap_err().to_string();
    assert!(error.contains("more than 4096 buckets"), "{error}");
}

#[test]
fn a_state_that_has_exactly_the_most_buckets_is_accepted_when_consistent() {
    let mut sketch = QuantileSketch::new(0.001, MAX_BUCKETS).unwrap();
    let mut rng = Rng(9);
    for _ in 0..100_000 {
        sketch.insert(rng.unit() * 1e6 + 1.0);
    }
    assert!(sketch.bucket_count() <= MAX_BUCKETS);
    let text = serde_json::to_string(&sketch).unwrap();
    let back = serde_json::from_str::<QuantileSketch>(&text).unwrap();
    assert_eq!(back.state().buckets, sketch.state().buckets);
}
