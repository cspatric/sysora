use std::sync::{Arc, Mutex, PoisonError};

use serde_json::Value;
use sysora_audit::CheckRecord;
use sysora_cognition::Mechanism;
use sysora_harness::{Answer, PipelineV1, ProbeRunner, State, Verdict, Verification, Verifier};

use crate::diagnosis::{
    Confidence, DIAGNOSIS_SCHEMA, Diagnosis, Falsifier, FalsifierOutcome, FalsifierResult,
    Hypothesis, Proposal,
};
use crate::evidence::{EvidenceTable, Item, clean, fact_name};
use crate::probes::{Ledger, ProbeArgs};
use crate::revise::{Stance, contradiction_factor, lower, stance};
use crate::role::TOOL_PROBE_RUN;

pub const QUOTE_TOLERANCE: f64 = 0.005;
pub const MAX_REASON_BYTES: usize = 120;
pub const COUNTED_CHECKS: [&str; 7] =
    ["citations", "citation", "support", "contradict", "quote", "falsifier", "grounding"];

#[derive(Clone, Debug, PartialEq)]
pub struct Evaluation {
    pub proposal: Proposal,
    pub diagnosis: Diagnosis,
    pub verification: Verification,
    pub claims_total: usize,
    pub claims_unsupported: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Attempt {
    pub number: u32,
    pub verdict: Verdict,
    pub checks: Vec<CheckRecord>,
    pub evaluation: Option<Evaluation>,
}

#[derive(Debug, Default)]
pub struct Findings {
    attempts: Vec<Attempt>,
}

impl Findings {
    pub fn attempts(&self) -> &[Attempt] {
        &self.attempts
    }

    pub fn latest(&self) -> Option<&Attempt> {
        self.attempts.last()
    }

    pub fn latest_evaluation(&self) -> Option<&Evaluation> {
        self.attempts.iter().rev().find_map(|attempt| attempt.evaluation.as_ref())
    }
}

pub type SharedFindings = Arc<Mutex<Findings>>;

#[derive(Debug)]
pub struct DiagnosisVerifier {
    case_id: String,
    table: EvidenceTable,
    ledger: Arc<Ledger>,
    pipeline: PipelineV1,
    probing_allowed: bool,
    findings: SharedFindings,
}

fn record(name: &str, outcome: &str, detail: &str) -> CheckRecord {
    CheckRecord::new(name, outcome, detail)
}

fn bearing(item: &Item, mechanism: Mechanism) -> (bool, bool) {
    let mut supports = false;
    let mut contradicts = false;
    for (fact, holds) in &item.facts {
        match stance(mechanism, *fact, *holds) {
            Stance::Supports => supports = true,
            Stance::Contradicts => contradicts = true,
            Stance::Neutral => {}
        }
    }
    (supports, contradicts)
}

fn leading_index(proposal: &Proposal) -> usize {
    let mut best = 0;
    for (index, hypothesis) in proposal.hypotheses.iter().enumerate() {
        if hypothesis.belief > proposal.hypotheses[best].belief {
            best = index;
        }
    }
    best
}

impl DiagnosisVerifier {
    pub fn new(
        case_id: &str,
        table: EvidenceTable,
        ledger: Arc<Ledger>,
        probing_allowed: bool,
        findings: SharedFindings,
    ) -> Self {
        Self {
            case_id: case_id.to_owned(),
            table,
            ledger,
            pipeline: PipelineV1::default(),
            probing_allowed,
            findings,
        }
    }

    fn citable(&self) -> EvidenceTable {
        self.table.clone().with(self.ledger.model_items())
    }

    fn support_checks(proposal: &Proposal, citable: &EvidenceTable) -> Vec<CheckRecord> {
        let mut checks = Vec::new();
        for hypothesis in proposal
            .hypotheses
            .iter()
            .filter(|hypothesis| hypothesis.mechanism != Mechanism::Undetermined)
        {
            for (listed, wanted, name) in [
                (&hypothesis.supporting, Stance::Supports, "support"),
                (&hypothesis.contradicting, Stance::Contradicts, "contradict"),
            ] {
                for id in listed {
                    let Some(item) = citable.get(id) else {
                        continue;
                    };
                    let (supports, contradicts) = bearing(item, hypothesis.mechanism);
                    let holds = match wanted {
                        Stance::Supports => supports && !contradicts,
                        _ => contradicts,
                    };
                    let label = format!("{id} for {}", hypothesis.mechanism.as_str());
                    if item.facts.is_empty() {
                        checks.push(record(name, "fail", &format!("{label}: it carries no fact")));
                    } else if holds {
                        checks.push(record(name, "pass", &label));
                    } else {
                        checks.push(record(name, "fail", &format!("{label}: it does not {name}")));
                    }
                }
            }
        }
        checks
    }

    fn grounding_check(proposal: &Proposal, citable: &EvidenceTable) -> CheckRecord {
        let leading = &proposal.hypotheses[leading_index(proposal)];
        if leading.mechanism == Mechanism::Undetermined {
            return record("grounding", "pass", "the answer claims no mechanism");
        }
        let grounded = leading.supporting.iter().any(|id| {
            citable.get(id).is_some_and(|item| {
                let (supports, contradicts) = bearing(item, leading.mechanism);
                supports && !contradicts
            })
        });
        if grounded {
            record("grounding", "pass", "the leading mechanism cites supporting evidence")
        } else {
            record("grounding", "fail", "the leading mechanism cites no evidence that supports it")
        }
    }

    fn quote_checks(proposal: &Proposal, citable: &EvidenceTable) -> Vec<CheckRecord> {
        proposal
            .quotes
            .iter()
            .map(|quote| {
                let actual =
                    citable.get(&quote.evidence).and_then(|item| item.numbers.get(&quote.name));
                let label = format!("{} {}", quote.evidence, quote.name);
                match actual {
                    None => record("quote", "fail", &format!("{label}: no such number")),
                    Some(actual)
                        if (quote.value - actual).abs()
                            <= QUOTE_TOLERANCE * actual.abs().max(1.0) =>
                    {
                        record("quote", "pass", &label)
                    }
                    Some(_) => record(
                        "quote",
                        "fail",
                        &format!("{label}: the number differs from the evidence"),
                    ),
                }
            })
            .collect()
    }

    fn run_falsifier(
        probes: &dyn ProbeRunner,
        falsifier: &Falsifier,
    ) -> (FalsifierOutcome, Option<String>) {
        let args = ProbeArgs {
            probe: falsifier.probe.clone(),
            target: falsifier.target.clone(),
            family: None,
        };
        match probes.run(TOOL_PROBE_RUN, &args.to_value()) {
            Err(reason) => (FalsifierOutcome::NotRun(clean(&reason, MAX_REASON_BYTES)), None),
            Ok(value) => {
                let evidence = value.get("evidence").and_then(Value::as_str).map(str::to_owned);
                let state = value.get("state").and_then(Value::as_str).unwrap_or("unknown");
                if state != "observed" {
                    return (
                        FalsifierOutcome::NotRun(format!("the probe ended {}", clean(state, 16))),
                        evidence,
                    );
                }
                match value
                    .pointer(&format!("/facts/{}", fact_name(falsifier.fact)))
                    .and_then(Value::as_bool)
                {
                    Some(true) => (FalsifierOutcome::Held, evidence),
                    Some(false) => (FalsifierOutcome::Contradicted, evidence),
                    None => (
                        FalsifierOutcome::NotRun("the probe did not observe that fact".to_owned()),
                        evidence,
                    ),
                }
            }
        }
    }

    fn falsification(
        &self,
        proposal: &Proposal,
        probes: &dyn ProbeRunner,
        checks: &mut Vec<CheckRecord>,
    ) -> Vec<(usize, FalsifierResult)> {
        let leading = leading_index(proposal);
        let _guard = self.ledger.begin_checks();
        let mut results = Vec::new();
        for (index, falsifier) in proposal.falsifiers() {
            let (outcome, evidence) = Self::run_falsifier(probes, falsifier);
            let label = format!("{} shows {}", falsifier.probe, fact_name(falsifier.fact));
            let mine = index == leading;
            let (status, detail) = match (&outcome, mine) {
                (FalsifierOutcome::Held, _) => ("pass", label.clone()),
                (FalsifierOutcome::Contradicted, true) => (
                    "fail",
                    format!(
                        "{label}: the probe showed the opposite, so the leading hypothesis is contradicted"
                    ),
                ),
                (FalsifierOutcome::Contradicted, false) => (
                    "pass",
                    format!("{label}: the probe showed the opposite, the alternative loses belief"),
                ),
                (FalsifierOutcome::NotRun(reason), true) => {
                    ("inconclusive", format!("{label}: not run, {reason}"))
                }
                (FalsifierOutcome::NotRun(reason), false) => {
                    ("skipped", format!("{label}: not run, {reason}"))
                }
            };
            checks.push(record("falsifier", status, &detail));
            results.push((
                index,
                FalsifierResult {
                    probe: falsifier.probe.clone(),
                    target: falsifier.target.clone(),
                    fact: falsifier.fact,
                    outcome,
                    evidence,
                },
            ));
        }
        results
    }

    fn assemble(
        proposal: &Proposal,
        case_id: &str,
        results: &[(usize, FalsifierResult)],
    ) -> Diagnosis {
        let mut ranked: Vec<(usize, Hypothesis)> = proposal
            .hypotheses
            .iter()
            .enumerate()
            .map(|(index, stated)| {
                let mine: Vec<FalsifierResult> = results
                    .iter()
                    .filter(|(owner, _)| *owner == index)
                    .map(|(_, result)| result.clone())
                    .collect();
                let factors: Vec<f64> = mine
                    .iter()
                    .filter(|result| result.outcome == FalsifierOutcome::Contradicted)
                    .map(|result| contradiction_factor(stated.mechanism, result.fact))
                    .collect();
                (
                    index,
                    Hypothesis {
                        rank: 0,
                        mechanism: stated.mechanism,
                        belief: lower(stated.belief, &factors),
                        stated_belief: stated.belief,
                        explanation: clean(&stated.explanation, 300),
                        supporting: stated.supporting.clone(),
                        contradicting: stated.contradicting.clone(),
                        falsifiers: mine,
                    },
                )
            })
            .collect();
        ranked.sort_by(|a, b| b.1.belief.total_cmp(&a.1.belief).then(a.0.cmp(&b.0)));
        let hypotheses: Vec<Hypothesis> = ranked
            .into_iter()
            .enumerate()
            .map(|(position, (_, mut hypothesis))| {
                hypothesis.rank = position + 1;
                hypothesis
            })
            .collect();
        let leading = &hypotheses[0];
        let held = leading.falsifiers.iter().any(|result| result.outcome == FalsifierOutcome::Held);
        let computed = if leading.mechanism == Mechanism::Undetermined {
            Confidence::Undetermined
        } else if held {
            Confidence::of_belief(leading.belief)
        } else {
            Confidence::of_belief(leading.belief).min(Confidence::Low)
        };
        let mut not_examined: Vec<String> =
            proposal.not_examined.iter().map(|item| clean(item, 160)).collect();
        for result in hypotheses.iter().flat_map(|hypothesis| &hypothesis.falsifiers) {
            if let FalsifierOutcome::NotRun(reason) = &result.outcome {
                not_examined.push(clean(
                    &format!("{} for {}: {reason}", result.probe, fact_name(result.fact)),
                    160,
                ));
            }
        }
        Diagnosis {
            schema: DIAGNOSIS_SCHEMA,
            case_id: case_id.to_owned(),
            summary: clean(&proposal.summary, 600),
            confidence: computed.min(proposal.confidence),
            stated_confidence: proposal.confidence,
            hypotheses,
            unknowns: proposal.unknowns.iter().map(|item| clean(item, 160)).collect(),
            not_examined,
        }
    }

    pub fn evaluate(
        &self,
        proposal: Proposal,
        answer: &Answer,
        state: &State,
        probes: &dyn ProbeRunner,
    ) -> Evaluation {
        let citable = self.citable();
        let mut citations = proposal.cited();
        for id in &answer.citations {
            if !citations.contains(id) {
                citations.push(id.clone());
            }
        }
        let merged = Answer {
            answer: answer.answer.clone(),
            citations,
            claims: answer.claims.clone(),
            probes: answer.probes.clone(),
        };
        let mut known = state.clone();
        known.evidence.extend(self.table.ids().cloned());
        let mut checks = self.pipeline.verify(&merged, &known, probes).checks;
        checks.extend(Self::support_checks(&proposal, &citable));
        checks.push(Self::grounding_check(&proposal, &citable));
        checks.extend(Self::quote_checks(&proposal, &citable));
        let leading = &proposal.hypotheses[leading_index(&proposal)];
        if leading.mechanism != Mechanism::Undetermined && leading.falsifiers.is_empty() {
            if self.probing_allowed {
                checks.push(record(
                    "falsifier",
                    "fail",
                    "the leading hypothesis offers no falsifier",
                ));
            } else {
                checks.push(record("falsifier", "skipped", "no probe is allowed in this session"));
            }
        }
        let results = self.falsification(&proposal, probes, &mut checks);
        let diagnosis = Self::assemble(&proposal, &self.case_id, &results);
        let verdict = if checks.iter().any(|check| check.outcome == "fail") {
            Verdict::Fail
        } else if checks.iter().any(|check| check.outcome == "inconclusive") {
            Verdict::Inconclusive
        } else {
            Verdict::Pass
        };
        let counted: Vec<&CheckRecord> =
            checks.iter().filter(|check| COUNTED_CHECKS.contains(&check.name.as_str())).collect();
        let claims_total = counted.len();
        let claims_unsupported = counted.iter().filter(|check| check.outcome == "fail").count();
        Evaluation {
            proposal,
            diagnosis,
            verification: Verification { verdict, checks },
            claims_total,
            claims_unsupported,
        }
    }

    fn remember(&self, verdict: Verdict, checks: Vec<CheckRecord>, evaluation: Option<Evaluation>) {
        let mut findings = self.findings.lock().unwrap_or_else(PoisonError::into_inner);
        let number = u32::try_from(findings.attempts.len() + 1).unwrap_or(u32::MAX);
        findings.attempts.push(Attempt { number, verdict, checks, evaluation });
    }
}

impl Verifier for DiagnosisVerifier {
    fn verify(&self, answer: &Answer, state: &State, probes: &dyn ProbeRunner) -> Verification {
        let proposal = match Proposal::parse(&answer.answer) {
            Ok(proposal) => proposal,
            Err(message) => {
                let checks = vec![record("schema", "fail", &message)];
                self.remember(Verdict::Fail, checks.clone(), None);
                return Verification { verdict: Verdict::Fail, checks };
            }
        };
        let evaluation = self.evaluate(proposal, answer, state, probes);
        let verification = evaluation.verification.clone();
        self.remember(verification.verdict, verification.checks.clone(), Some(evaluation));
        verification
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;
    use sysora_cognition::Mechanism;
    use sysora_harness::{Answer, State, Verdict, Verifier};

    use super::{DiagnosisVerifier, Evaluation, SharedFindings};
    use crate::diagnosis::{Confidence, FalsifierOutcome, Proposal};
    use crate::evidence::EvidenceTable;
    use crate::probes::{Ledger, ProbeTool};
    use crate::role::ProbeAllowance;
    use crate::snapshot::{CgroupSnapshot, HostSnapshot, Materialized};
    use crate::testing::{DirectRunner, call, case, near_limit, probes_over};

    struct Env {
        _host: Materialized,
        ledger: Arc<Ledger>,
        verifier: DiagnosisVerifier,
        findings: SharedFindings,
        runner: DirectRunner,
    }

    fn env(snapshot: &HostSnapshot, probing: bool) -> Env {
        let (host, local) = probes_over(snapshot, ProbeAllowance::default(), false);
        let ledger = Arc::clone(local.ledger());
        let runner = DirectRunner(ProbeTool::new(local).unwrap());
        let findings = SharedFindings::default();
        let verifier = DiagnosisVerifier::new(
            "incident-1",
            EvidenceTable::from_case(&case()),
            Arc::clone(&ledger),
            probing,
            Arc::clone(&findings),
        );
        Env { _host: host, ledger, verifier, findings, runner }
    }

    fn proposal(hypotheses: &str, quotes: &str) -> Proposal {
        Proposal::parse(&format!(
            r#"{{"schema":1,"summary":"The control group is at its limit.","confidence":"high","hypotheses":{hypotheses},"quotes":{quotes},"unknowns":[],"not_examined":[]}}"#
        ))
        .unwrap()
    }

    const LIMIT: &str = r#"[{"mechanism":"memory_cgroup_limit","belief":0.7,"explanation":"memory sits at the limit","supporting":["fact:cgroup_memory_near_limit"],"contradicting":[],"falsifiers":[{"probe":"cgroup_stats","target":"cgroup","fact":"cgroup_memory_events"}]}]"#;

    fn judge(env: &Env, proposal: &Proposal) -> Evaluation {
        judge_in(env, proposal, &State::default())
    }

    fn judge_in(env: &Env, proposal: &Proposal, state: &State) -> Evaluation {
        let answer = Answer {
            answer: serde_json::to_string(proposal).unwrap(),
            citations: Vec::new(),
            claims: Vec::new(),
            probes: Vec::new(),
        };
        env.verifier.evaluate(proposal.clone(), &answer, state, &env.runner)
    }

    fn failed(evaluation: &Evaluation, name: &str) -> bool {
        evaluation
            .verification
            .checks
            .iter()
            .any(|check| check.name == name && check.outcome == "fail")
    }

    fn quiet_cgroup() -> HostSnapshot {
        let mut snapshot = near_limit();
        snapshot.cgroup = CgroupSnapshot {
            memory_current: Some(960),
            memory_max: Some(1_000),
            memory_max_events: Some(0),
            oom_kills: Some(0),
            memory_pressure: Some(1.0),
            ..CgroupSnapshot::default()
        };
        snapshot
    }

    #[test]
    fn a_supported_diagnosis_with_a_held_falsifier_passes_and_keeps_its_belief() {
        let env = env(&near_limit(), true);
        let evaluation = judge(&env, &proposal(LIMIT, "[]"));
        assert_eq!(
            evaluation.verification.verdict,
            Verdict::Pass,
            "{:?}",
            evaluation.verification.checks
        );
        let leading = evaluation.diagnosis.leading().unwrap();
        assert_eq!(leading.mechanism, Mechanism::MemoryCgroupLimit);
        assert!((leading.belief - 0.7).abs() < 1e-9);
        assert_eq!(leading.falsifiers[0].outcome, FalsifierOutcome::Held);
        assert_eq!(leading.falsifiers[0].evidence.as_deref(), Some("check:1"));
        assert_eq!(evaluation.diagnosis.confidence, Confidence::Medium);
        assert_eq!(evaluation.claims_unsupported, 0);
        assert!(evaluation.claims_total >= 3);
    }

    #[test]
    fn a_falsifier_the_probe_contradicts_fails_the_answer_and_lowers_the_belief() {
        let env = env(&quiet_cgroup(), true);
        let evaluation = judge(&env, &proposal(LIMIT, "[]"));
        assert_eq!(evaluation.verification.verdict, Verdict::Fail);
        assert!(failed(&evaluation, "falsifier"));
        let leading = evaluation.diagnosis.leading().unwrap();
        assert_eq!(leading.falsifiers[0].outcome, FalsifierOutcome::Contradicted);
        assert!((leading.stated_belief - 0.7).abs() < 1e-9);
        assert!(leading.belief < 0.4, "{}", leading.belief);
        assert!(evaluation.diagnosis.confidence < Confidence::Medium);
        assert!(evaluation.claims_unsupported >= 1);
    }

    #[test]
    fn a_probe_that_could_not_observe_the_fact_is_inconclusive_and_not_a_contradiction() {
        let mut snapshot = near_limit();
        snapshot.cgroup.memory_max_events = None;
        snapshot.cgroup.oom_kills = None;
        let env = env(&snapshot, true);
        let evaluation = judge(&env, &proposal(LIMIT, "[]"));
        assert_eq!(evaluation.verification.verdict, Verdict::Inconclusive);
        let leading = evaluation.diagnosis.leading().unwrap();
        assert!(matches!(leading.falsifiers[0].outcome, FalsifierOutcome::NotRun(_)));
        assert!((leading.belief - leading.stated_belief).abs() < 1e-9);
        assert_ne!(evaluation.diagnosis.not_examined, Vec::<String>::new());
        let mut absent = near_limit();
        absent.cgroup_path = None;
        let env = env_without_cgroup(&absent);
        let evaluation = judge(&env, &proposal(LIMIT, "[]"));
        assert_eq!(evaluation.verification.verdict, Verdict::Inconclusive);
    }

    fn env_without_cgroup(snapshot: &HostSnapshot) -> Env {
        env(snapshot, true)
    }

    #[test]
    fn a_citation_that_names_no_evidence_fails() {
        let env = env(&near_limit(), true);
        let invented = LIMIT.replace("fact:cgroup_memory_near_limit", "fact:invented_one");
        let evaluation = judge(&env, &proposal(&invented, "[]"));
        assert_eq!(evaluation.verification.verdict, Verdict::Fail);
        assert!(failed(&evaluation, "citation"));
    }

    #[test]
    fn evidence_that_contradicts_the_mechanism_cannot_be_cited_in_its_support() {
        let env = env(&near_limit(), true);
        let wrong = LIMIT
            .replace("memory_cgroup_limit", "disk_space_exhaustion")
            .replace("cgroup_stats", "filesystem")
            .replace("\"target\":\"cgroup\"", "\"target\":\"mount_1\"")
            .replace("cgroup_memory_events", "filesystem_full");
        let evaluation = judge(&env, &proposal(&wrong, "[]"));
        assert!(failed(&evaluation, "support"));
        assert!(failed(&evaluation, "grounding"));
        assert_eq!(evaluation.verification.verdict, Verdict::Fail);
    }

    #[test]
    fn a_contradicting_citation_must_contradict_and_a_non_fact_cannot_support() {
        let env = env(&near_limit(), true);
        let neutral = LIMIT.replace(
            r#""contradicting":[]"#,
            r#""contradicting":["fact:cgroup_memory_near_limit"]"#,
        );
        assert!(failed(&judge(&env, &proposal(&neutral, "[]")), "contradict"));
        let context = LIMIT.replace("fact:cgroup_memory_near_limit", "case:summary");
        let evaluation = judge(&env, &proposal(&context, "[]"));
        assert!(failed(&evaluation, "support"));
    }

    #[test]
    fn quoted_numbers_must_match_the_evidence() {
        let env = env(&near_limit(), true);
        let good = r#"[{"evidence":"case:summary","name":"leading_belief","value":0.62}]"#;
        assert_eq!(judge(&env, &proposal(LIMIT, good)).verification.verdict, Verdict::Pass);
        let wrong = r#"[{"evidence":"case:summary","name":"leading_belief","value":0.9}]"#;
        assert!(failed(&judge(&env, &proposal(LIMIT, wrong)), "quote"));
        let unknown = r#"[{"evidence":"case:summary","name":"made_up","value":1}]"#;
        assert!(failed(&judge(&env, &proposal(LIMIT, unknown)), "quote"));
        let absent = r#"[{"evidence":"run:9","name":"x","value":1}]"#;
        assert!(failed(&judge(&env, &proposal(LIMIT, absent)), "quote"));
    }

    #[test]
    fn numbers_from_probes_the_model_ran_can_be_quoted_and_check_runs_cannot_be_cited() {
        let env = env(&near_limit(), true);
        let tool = &env.runner;
        let seen = call(&tool.0, &json!({"probe": "cgroup_stats", "target": "cgroup"})).unwrap();
        assert_eq!(seen["evidence"], "run:1");
        let mut state = State::default();
        state.evidence.insert("run:1".to_owned());
        let quote = r#"[{"evidence":"run:1","name":"memory_current","value":960}]"#;
        let evaluation = judge_in(&env, &proposal(LIMIT, quote), &state);
        assert_eq!(
            evaluation.verification.verdict,
            Verdict::Pass,
            "{:?}",
            evaluation.verification.checks
        );
        let unseen = judge(&env, &proposal(LIMIT, quote));
        assert!(failed(&unseen, "citation"));
        let check = LIMIT.replace("fact:cgroup_memory_near_limit", "check:1");
        assert!(failed(&judge_in(&env, &proposal(&check, "[]"), &state), "citation"));
        assert!(env.ledger.records().len() >= 3);
    }

    #[test]
    fn the_leading_hypothesis_needs_a_falsifier_when_probes_are_allowed() {
        let bare = LIMIT.replace(
            r#","falsifiers":[{"probe":"cgroup_stats","target":"cgroup","fact":"cgroup_memory_events"}]"#,
            "",
        );
        let allowed = env(&near_limit(), true);
        let evaluation = judge(&allowed, &proposal(&bare, "[]"));
        assert!(failed(&evaluation, "falsifier"));
        let barred = env(&near_limit(), false);
        let evaluation = judge(&barred, &proposal(&bare, "[]"));
        assert_eq!(evaluation.verification.verdict, Verdict::Pass);
        assert_eq!(evaluation.diagnosis.confidence, Confidence::Low);
    }

    #[test]
    fn a_contradicted_alternative_loses_belief_without_failing_the_answer() {
        let env = env(&near_limit(), true);
        let two = r#"[{"mechanism":"memory_cgroup_limit","belief":0.6,"explanation":"at the limit","supporting":["fact:cgroup_memory_near_limit"],"contradicting":[],"falsifiers":[{"probe":"cgroup_stats","target":"cgroup","fact":"cgroup_memory_events"}]},
        {"mechanism":"memory_global_reclaim","belief":0.3,"explanation":"the host runs short","supporting":[],"contradicting":["fact:host_memory_low"],"falsifiers":[{"probe":"host_memory","fact":"host_memory_low"}]}]"#;
        let evaluation = judge(&env, &proposal(two, "[]"));
        assert_eq!(
            evaluation.verification.verdict,
            Verdict::Pass,
            "{:?}",
            evaluation.verification.checks
        );
        let second = &evaluation.diagnosis.hypotheses[1];
        assert_eq!(second.mechanism, Mechanism::MemoryGlobalReclaim);
        assert_eq!(second.rank, 2);
        assert!(second.belief < second.stated_belief);
        assert_eq!(second.falsifiers[0].outcome, FalsifierOutcome::Contradicted);
    }

    #[test]
    fn a_contradiction_can_change_the_ranking() {
        let env = env(&quiet_cgroup(), true);
        let two = r#"[{"mechanism":"memory_cgroup_limit","belief":0.45,"explanation":"at the limit","supporting":["fact:cgroup_memory_near_limit"],"contradicting":[],"falsifiers":[{"probe":"cgroup_stats","target":"cgroup","fact":"cgroup_memory_events"}]},
        {"mechanism":"memory_global_reclaim","belief":0.4,"explanation":"the host runs short","supporting":[],"contradicting":[],"falsifiers":[]}]"#;
        let evaluation = judge(&env, &proposal(two, "[]"));
        assert_eq!(
            evaluation.diagnosis.leading().unwrap().mechanism,
            Mechanism::MemoryGlobalReclaim
        );
        assert_eq!(evaluation.diagnosis.hypotheses[1].mechanism, Mechanism::MemoryCgroupLimit);
    }

    #[test]
    fn an_undetermined_answer_needs_no_falsifier_and_claims_no_confidence() {
        let env = env(&near_limit(), true);
        let none = r#"[{"mechanism":"undetermined","belief":0.8,"explanation":"nothing fits","supporting":["case:summary"],"contradicting":[],"falsifiers":[]}]"#;
        let evaluation = judge(&env, &proposal(none, "[]"));
        assert_eq!(evaluation.verification.verdict, Verdict::Pass);
        assert_eq!(evaluation.diagnosis.confidence, Confidence::Undetermined);
    }

    #[test]
    fn an_answer_that_is_not_a_diagnosis_fails_the_schema_and_is_remembered() {
        let env = env(&near_limit(), true);
        let answer = Answer {
            answer: "the disk is full, trust me".to_owned(),
            citations: vec!["fact:cgroup_memory_near_limit".to_owned()],
            claims: Vec::new(),
            probes: Vec::new(),
        };
        let verification = env.verifier.verify(&answer, &State::default(), &env.runner);
        assert_eq!(verification.verdict, Verdict::Fail);
        assert_eq!(verification.checks[0].name, "schema");
        let findings = env.findings.lock().unwrap();
        assert_eq!(findings.attempts().len(), 1);
        assert!(findings.latest_evaluation().is_none());
    }

    #[test]
    fn the_checks_of_every_attempt_are_kept_for_the_escalation_record() {
        let env = env(&quiet_cgroup(), true);
        let answer = Answer {
            answer: serde_json::to_string(&proposal(LIMIT, "[]")).unwrap(),
            citations: Vec::new(),
            claims: Vec::new(),
            probes: Vec::new(),
        };
        env.verifier.verify(&answer, &State::default(), &env.runner);
        env.verifier.verify(&answer, &State::default(), &env.runner);
        let findings = env.findings.lock().unwrap();
        assert_eq!(findings.attempts().len(), 2);
        assert_eq!(findings.latest().unwrap().number, 2);
        assert!(findings.latest_evaluation().is_some());
    }
}
