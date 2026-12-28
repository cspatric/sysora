#![allow(
    clippy::unwrap_used,
    clippy::print_stdout,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]

use sysora_event_engine::{DEFAULT_MAX_BUCKETS, MAX_BUCKETS, QuantileSketch};

fn spread(state: &mut u64) -> f64 {
    *state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
    #[allow(clippy::cast_precision_loss)]
    let unit = (*state >> 33) as f64 / f64::from(1_u32 << 31);
    (unit * 60.0 - 30.0).exp()
}

#[test]
fn a_full_sketch_stays_inside_the_stated_memory_bound() {
    for max_buckets in [64, DEFAULT_MAX_BUCKETS, MAX_BUCKETS] {
        let mut sketch = QuantileSketch::new(0.001, max_buckets).unwrap();
        let mut state = 12_345_u64;
        let mut largest = 0;
        for _ in 0..300_000 {
            sketch.insert(spread(&mut state));
            largest = largest.max(sketch.memory_bytes());
        }
        let bound = QuantileSketch::memory_bound(max_buckets);
        println!(
            "max_buckets {max_buckets}: buckets {}, largest {largest} B, bound {bound} B",
            sketch.bucket_count()
        );
        assert!(sketch.bucket_count() <= max_buckets);
        assert!(largest <= bound, "{largest} above {bound}");
    }
}

#[test]
fn a_merge_keeps_the_result_inside_the_bound() {
    let mut state = 99_u64;
    let mut left = QuantileSketch::new(0.001, 512).unwrap();
    let mut right = QuantileSketch::new(0.001, 512).unwrap();
    for _ in 0..100_000 {
        left.insert(spread(&mut state));
        right.insert(spread(&mut state));
    }
    left.merge(&right).unwrap();
    assert!(left.bucket_count() <= 512);
    assert!(left.memory_bytes() <= QuantileSketch::memory_bound(512));
}
