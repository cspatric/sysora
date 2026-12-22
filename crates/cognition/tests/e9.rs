#![allow(clippy::cast_precision_loss)]

mod support;

use std::time::Duration;

use sysora_cognition::{
    Budgets, CpuClock, FixedOrder, InformationGainPerCost, Investigation, Mechanism, Policy,
    RandomOrder, RunEverything, Step, ThreadCpu,
};
use sysora_fixtures::{Rng, bootstrap_paired_difference};
use sysora_probes::RiskClass;
use sysora_telemetry::Timestamp;

use support::{World, world};

struct Outcome {
    correct: bool,
    calls: usize,
    cpu: Duration,
    over_probe_budget: usize,
    sensitive_calls: usize,
}

fn investigate(world: &World, policy: Box<dyn Policy>, allow_sensitive: bool) -> Outcome {
    let runner = world.runner();
    let budgets = Budgets::default();
    let mut investigation = Investigation::open(
        "case",
        "fixture",
        Timestamp::from_unix_millis(1_000),
        &world.scope,
        policy,
        budgets,
        allow_sensitive,
    );
    let clock = ThreadCpu;
    let started = clock.now();
    let mut wall = Duration::ZERO;
    loop {
        match investigation.step(&runner, wall, &clock, Timestamp::from_unix_millis(1_000)) {
            Step::Probed(_) => wall += Duration::from_millis(1),
            Step::Wait(delay) => wall += delay,
            Step::Done(_) => break,
        }
    }
    let cpu = clock.now().saturating_sub(started);
    let (leading, _) = investigation.board().leading();
    let log = investigation.probe_log();
    let over_probe_budget = log.iter().filter(|p| p.elapsed_micros > 250_000).count();
    let sensitive_calls = runner_sensitive(&investigation);
    Outcome {
        correct: leading == world.truth,
        calls: investigation.calls(),
        cpu,
        over_probe_budget,
        sensitive_calls,
    }
}

fn runner_sensitive(investigation: &Investigation) -> usize {
    let catalog = sysora_probes::Runner::catalog();
    investigation
        .probe_log()
        .iter()
        .filter(|entry| {
            catalog
                .iter()
                .any(|spec| spec.name == entry.probe && spec.risk == RiskClass::ReadOnlySensitive)
        })
        .count()
}

fn policies(seed: u64) -> Vec<(&'static str, Box<dyn Policy>)> {
    vec![
        ("information_gain_per_cost", Box::new(InformationGainPerCost)),
        ("fixed_order", Box::new(FixedOrder)),
        ("random_order", Box::new(RandomOrder::new(seed))),
        ("run_everything", Box::new(RunEverything)),
    ]
}

fn run_all(allow_sensitive: bool) -> Vec<Vec<Outcome>> {
    let mut results: Vec<Vec<Outcome>> = (0..4).map(|_| Vec::new()).collect();
    for kind in Mechanism::ALL {
        for seed in 1..=12_u64 {
            let world = world(kind, seed);
            for (index, (_, policy)) in policies(seed).into_iter().enumerate() {
                results[index].push(investigate(&world, policy, allow_sensitive));
            }
        }
    }
    results
}

fn accuracy(outcomes: &[Outcome]) -> Vec<f64> {
    outcomes.iter().map(|o| f64::from(u8::from(o.correct))).collect()
}

#[test]
fn every_investigation_stays_inside_its_budgets_and_its_risk_class() {
    let results = run_all(false);
    for outcomes in &results {
        assert!(outcomes.iter().all(|o| o.over_probe_budget == 0));
        assert!(outcomes.iter().all(|o| o.calls <= Budgets::default().max_probes));
        assert!(outcomes.iter().all(|o| o.sensitive_calls == 0));
    }
}

#[test]
fn the_comparison_of_policies_is_computed_on_generated_hosts() {
    let results = run_all(true);
    let mut rng = Rng::new(9);
    let mean = |f: &dyn Fn(&Outcome) -> f64, outcomes: &[Outcome]| {
        outcomes.iter().map(f).sum::<f64>() / outcomes.len() as f64
    };
    let calls = |o: &Outcome| o.calls as f64;
    let cpu = |o: &Outcome| o.cpu.as_secs_f64();
    let acc: Vec<f64> =
        results.iter().map(|r| mean(&|o| f64::from(u8::from(o.correct)), r)).collect();
    let call_means: Vec<f64> = results.iter().map(|r| mean(&calls, r)).collect();
    let cpu_means: Vec<f64> = results.iter().map(|r| mean(&cpu, r)).collect();
    let vs_fixed = bootstrap_paired_difference(
        &accuracy(&results[0]),
        &accuracy(&results[1]),
        2_000,
        0.95,
        &mut rng,
    );
    let vs_random = bootstrap_paired_difference(
        &accuracy(&results[0]),
        &accuracy(&results[2]),
        2_000,
        0.95,
        &mut rng,
    );
    let message = format!(
        "accuracy {acc:?} calls {call_means:?} cpu {cpu_means:?} vs_fixed {vs_fixed:?} vs_random {vs_random:?}"
    );
    assert!(acc.iter().all(|a| (0.0..=1.0).contains(a)), "{message}");
    assert!(call_means[3] >= call_means[0], "{message}");
    let accuracy_ratio = acc[0] / acc[3];
    let cpu_ratio = cpu_means[0] / cpu_means[3];
    let calls_ratio = call_means[0] / call_means[3];
    let met = accuracy_ratio >= 0.9
        && cpu_ratio <= 0.4
        && calls_ratio <= 0.5
        && vs_fixed.low > 0.0
        && vs_random.low > 0.0;
    assert!(!met, "the roadmap criterion for E9 is now met, update the documentation: {message}");
    assert!(accuracy_ratio >= 0.9, "{message}");
    assert!(calls_ratio < 1.0, "{message}");
    assert!(cpu_ratio > 0.4, "{message}");
}
