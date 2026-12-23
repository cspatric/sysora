use std::collections::BTreeSet;
use std::fmt::Write as _;

use serde::Serialize;

use super::run::{
    ARM_MODEL, ARM_NO_PATCH, ARM_REFERENCE, ARM_REVERT_LAST, ArmResult, Evaluation, TaskResult,
};
use crate::report::Status;

const Z: f64 = 1.96;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Rate {
    pub hits: f64,
    pub of: u32,
    pub rate: f64,
    pub low: f64,
    pub high: f64,
}

pub fn wilson(hits: f64, of: u32) -> (f64, f64) {
    if of == 0 {
        return (0.0, 1.0);
    }
    let n = f64::from(of);
    let p = (hits / n).clamp(0.0, 1.0);
    let z2 = Z * Z;
    let denominator = 1.0 + z2 / n;
    let centre = (p + z2 / (2.0 * n)) / denominator;
    let spread = Z * (p * (1.0 - p) / n + z2 / (4.0 * n * n)).sqrt() / denominator;
    ((centre - spread).max(0.0), (centre + spread).min(1.0))
}

impl Rate {
    pub fn new(hits: f64, of: u32) -> Self {
        let (low, high) = wilson(hits, of);
        let rate = if of == 0 { 0.0 } else { hits / f64::from(of) };
        Self { hits, of, rate, low, high }
    }

    fn render(&self) -> String {
        let hits = if (self.hits - self.hits.round()).abs() < 1e-9 {
            format!("{:.0}", self.hits)
        } else {
            format!("{:.1}", self.hits)
        };
        format!(
            "{hits}/{} {:.0}% [{:.0}%, {:.0}%]",
            self.of,
            self.rate * 100.0,
            self.low * 100.0,
            self.high * 100.0
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ArmScore {
    pub arm: String,
    pub tasks: u32,
    pub resolved: Rate,
    pub resolved_when_defect_is_in_the_last_commit: Rate,
    pub resolved_when_defect_is_earlier: Rate,
    pub patches: u32,
    pub patches_with_regressions: u32,
    pub not_run: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LocalizationScore {
    pub method: String,
    pub tasks: u32,
    pub hit_at_1: Rate,
    pub hit_at_5: Rate,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ModelScore {
    pub sessions: u32,
    pub reported_verified: u32,
    pub verified_and_resolved: u32,
    pub verified_but_not_resolved: u32,
    pub resolved_but_not_verified: u32,
    pub unverified: u32,
    pub no_patch: u32,
    pub not_verifiable: u32,
    pub tool_calls: u64,
    pub tokens: u64,
    pub wall_ms: u64,
    pub patch_lines: u64,
    pub sources_changed: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Scorecard {
    pub tasks: u32,
    pub valid_tasks: u32,
    pub arms: Vec<ArmScore>,
    pub localization: Vec<LocalizationScore>,
    pub model: Option<ModelScore>,
}

fn exact(value: usize) -> f64 {
    f64::from(u32::try_from(value).unwrap_or(u32::MAX))
}

fn count(tasks: &[&TaskResult], test: impl Fn(&TaskResult) -> bool) -> u32 {
    u32::try_from(tasks.iter().filter(|task| test(task)).count()).unwrap_or(u32::MAX)
}

fn arm_score(arm: &str, tasks: &[&TaskResult]) -> Option<ArmScore> {
    let with: Vec<&TaskResult> =
        tasks.iter().copied().filter(|task| task.arms.contains_key(arm)).collect();
    if with.is_empty() {
        return None;
    }
    let resolved = |task: &TaskResult| task.arms.get(arm).is_some_and(ArmResult::resolved);
    let last: Vec<&TaskResult> =
        with.iter().copied().filter(|task| task.defect_in_last_commit).collect();
    let earlier: Vec<&TaskResult> =
        with.iter().copied().filter(|task| !task.defect_in_last_commit).collect();
    let patches = count(&with, |task| task.arms.get(arm).is_some_and(|r| r.produced_patch));
    Some(ArmScore {
        arm: arm.to_owned(),
        tasks: count(&with, |_| true),
        resolved: Rate::new(f64::from(count(&with, resolved)), count(&with, |_| true)),
        resolved_when_defect_is_in_the_last_commit: Rate::new(
            f64::from(count(&last, resolved)),
            count(&last, |_| true),
        ),
        resolved_when_defect_is_earlier: Rate::new(
            f64::from(count(&earlier, resolved)),
            count(&earlier, |_| true),
        ),
        patches,
        patches_with_regressions: count(&with, |task| {
            task.arms
                .get(arm)
                .is_some_and(|result| result.produced_patch && !result.regressions.is_empty())
        }),
        not_run: count(&with, |task| task.arms.get(arm).is_some_and(|result| !result.ran())),
    })
}

fn localization(tasks: &[&TaskResult]) -> Vec<LocalizationScore> {
    let total = count(tasks, |_| true);
    let at = |rank: fn(&TaskResult) -> Option<usize>, k: usize| {
        Rate::new(f64::from(count(tasks, |task| rank(task).is_some_and(|found| found <= k))), total)
    };
    let random = |k: usize| {
        let expected: f64 = tasks
            .iter()
            .map(|task| {
                let sources = exact(task.localization.sources.max(1));
                exact(k).min(sources) / sources
            })
            .sum();
        Rate::new(expected, total)
    };
    vec![
        LocalizationScore {
            method: "coder_locator".to_owned(),
            tasks: total,
            hit_at_1: at(|task| task.localization.rank, 1),
            hit_at_5: at(|task| task.localization.rank, 5),
        },
        LocalizationScore {
            method: "most_recently_changed_files".to_owned(),
            tasks: total,
            hit_at_1: at(|task| task.localization.recent_rank, 1),
            hit_at_5: at(|task| task.localization.recent_rank, 5),
        },
        LocalizationScore {
            method: "random_file_expected".to_owned(),
            tasks: total,
            hit_at_1: random(1),
            hit_at_5: random(5),
        },
    ]
}

fn model_score(tasks: &[&TaskResult]) -> Option<ModelScore> {
    let sessions: Vec<_> = tasks
        .iter()
        .filter_map(|task| task.arms.get(ARM_MODEL).map(|arm| (arm, arm.model.as_ref())))
        .collect();
    if sessions.is_empty() {
        return None;
    }
    let mut score = ModelScore {
        sessions: u32::try_from(sessions.len()).unwrap_or(u32::MAX),
        reported_verified: 0,
        verified_and_resolved: 0,
        verified_but_not_resolved: 0,
        resolved_but_not_verified: 0,
        unverified: 0,
        no_patch: 0,
        not_verifiable: 0,
        tool_calls: 0,
        tokens: 0,
        wall_ms: 0,
        patch_lines: 0,
        sources_changed: 0,
    };
    for (arm, facts) in sessions {
        let Some(facts) = facts else {
            continue;
        };
        score.tool_calls += u64::from(facts.tool_calls);
        score.tokens += facts.tokens;
        score.wall_ms += facts.wall_ms;
        score.patch_lines += facts.patch_lines as u64;
        score.sources_changed += u32::from(!facts.source_unchanged);
        match facts.status {
            Status::Verified => {
                score.reported_verified += 1;
                if arm.resolved() {
                    score.verified_and_resolved += 1;
                } else {
                    score.verified_but_not_resolved += 1;
                }
            }
            Status::Unverified => {
                score.unverified += 1;
                score.resolved_but_not_verified += u32::from(arm.resolved());
            }
            Status::NoPatch => score.no_patch += 1,
            Status::NotVerifiable => score.not_verifiable += 1,
            Status::Cancelled => {}
        }
    }
    Some(score)
}

impl Scorecard {
    pub fn of(evaluation: &Evaluation) -> Self {
        let all: Vec<&TaskResult> = evaluation.tasks.iter().collect();
        let valid: Vec<&TaskResult> = all.iter().copied().filter(|task| task.valid).collect();
        let arms = [ARM_NO_PATCH, ARM_REVERT_LAST, ARM_REFERENCE, ARM_MODEL]
            .iter()
            .filter_map(|arm| arm_score(arm, &valid))
            .collect();
        Self {
            tasks: count(&all, |_| true),
            valid_tasks: count(&valid, |_| true),
            arms,
            localization: localization(&valid),
            model: model_score(&valid),
        }
    }

    pub fn render(&self, evaluation: &Evaluation) -> String {
        let mut text = String::new();
        let _ = writeln!(
            text,
            "{} tasks, {} valid, seed {}",
            self.tasks, self.valid_tasks, evaluation.seed
        );
        let invalid: BTreeSet<&str> = evaluation
            .tasks
            .iter()
            .filter(|task| !task.valid)
            .map(|task| task.id.as_str())
            .collect();
        if !invalid.is_empty() {
            let _ = writeln!(
                text,
                "not scored: {}",
                invalid.into_iter().collect::<Vec<_>>().join(", ")
            );
        }
        let _ = writeln!(text, "\nresolution on the hidden tests, with a 95% Wilson interval");
        for arm in &self.arms {
            let _ = writeln!(
                text,
                "  {:<20} {}; defect in the last commit {}; earlier {}; patches {}, with regressions {}, tests not run {}",
                arm.arm,
                arm.resolved.render(),
                arm.resolved_when_defect_is_in_the_last_commit.render(),
                arm.resolved_when_defect_is_earlier.render(),
                arm.patches,
                arm.patches_with_regressions,
                arm.not_run
            );
        }
        let _ = writeln!(text, "\nlocalization of the file that holds the defect");
        for method in &self.localization {
            let _ = writeln!(
                text,
                "  {:<30} at 1 {}; at 5 {}",
                method.method,
                method.hit_at_1.render(),
                method.hit_at_5.render()
            );
        }
        if let Some(model) = &self.model {
            let _ = writeln!(
                text,
                "\nmodel: {} sessions, reported verified {} (resolved {}, not resolved {}), unverified {}, no patch {}, not verifiable {}, {} tool calls, {} tokens, {} ms, sources changed {}",
                model.sessions,
                model.reported_verified,
                model.verified_and_resolved,
                model.verified_but_not_resolved,
                model.unverified,
                model.no_patch,
                model.not_verifiable,
                model.tool_calls,
                model.tokens,
                model.wall_ms,
                model.sources_changed
            );
        } else {
            let _ = writeln!(text, "\nmodel: not run");
        }
        text
    }
}
