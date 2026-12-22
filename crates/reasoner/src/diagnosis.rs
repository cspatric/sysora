use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use sysora_cognition::{Fact, Mechanism, Scope, likelihood};
use sysora_probes::{CgroupRef, ProcessRef};

pub const DIAGNOSIS_SCHEMA: u32 = 1;
pub const MAX_ANSWER_BYTES: usize = 4_000;
pub const MAX_SUMMARY_BYTES: usize = 600;
pub const MAX_EXPLANATION_BYTES: usize = 300;
pub const MAX_ITEM_BYTES: usize = 160;
pub const MAX_HYPOTHESES: usize = 4;
pub const MAX_FALSIFIERS: usize = 4;
pub const MAX_QUOTES: usize = 6;
pub const MAX_LISTED: usize = 4;
pub const MAX_IDS: usize = 8;
pub const MAX_ID_BYTES: usize = 96;
pub const PREDICTION_FLOOR: f64 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    Undetermined,
    Low,
    Medium,
    High,
}

impl Confidence {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Undetermined => "undetermined",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }

    pub fn of_belief(belief: f64) -> Self {
        if belief >= 0.85 {
            Self::High
        } else if belief >= 0.6 {
            Self::Medium
        } else if belief >= 0.4 {
            Self::Low
        } else {
            Self::Undetermined
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Falsifier {
    pub probe: String,
    #[serde(default)]
    pub target: Option<String>,
    pub fact: Fact,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Quote {
    pub evidence: String,
    pub name: String,
    pub value: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposedHypothesis {
    pub mechanism: Mechanism,
    pub belief: f64,
    pub explanation: String,
    #[serde(default)]
    pub supporting: Vec<String>,
    #[serde(default)]
    pub contradicting: Vec<String>,
    #[serde(default)]
    pub falsifiers: Vec<Falsifier>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    pub schema: u32,
    pub summary: String,
    pub confidence: Confidence,
    pub hypotheses: Vec<ProposedHypothesis>,
    #[serde(default)]
    pub quotes: Vec<Quote>,
    #[serde(default)]
    pub unknowns: Vec<String>,
    #[serde(default)]
    pub not_examined: Vec<String>,
}

pub fn probe_facts(probe: &str) -> Vec<Fact> {
    let scope = Scope {
        process: Some(ProcessRef { pid: 1, start: 1 }),
        cgroup: CgroupRef::new("x"),
        mounts: vec!["/".to_owned()],
    };
    scope
        .candidates(true)
        .into_iter()
        .find(|candidate| candidate.name == probe)
        .map(|candidate| candidate.facts)
        .unwrap_or_default()
}

pub fn predicts(mechanism: Mechanism, fact: Fact) -> bool {
    likelihood(mechanism, fact) > PREDICTION_FLOOR
}

fn strip_fence(text: &str) -> &str {
    let trimmed = text.trim();
    let Some(rest) = trimmed.strip_prefix("```") else {
        return trimmed;
    };
    let rest = rest.strip_prefix("json").unwrap_or(rest);
    rest.trim_start_matches(['\r', '\n']).strip_suffix("```").map_or(trimmed, str::trim)
}

fn id_syntax(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && id.bytes().all(|byte| {
            byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || matches!(byte, b'_' | b':' | b'.' | b'-')
        })
}

fn short(text: &str, limit: usize) -> bool {
    !text.trim().is_empty() && text.len() <= limit && !text.chars().any(char::is_control)
}

fn optional_short(text: &str) -> bool {
    text.len() <= MAX_ITEM_BYTES && !text.chars().any(char::is_control) && !text.trim().is_empty()
}

impl Proposal {
    pub fn parse(text: &str) -> Result<Self, String> {
        let body = strip_fence(text);
        if body.len() > MAX_ANSWER_BYTES {
            return Err(format!("the answer is longer than {MAX_ANSWER_BYTES} bytes"));
        }
        let proposal: Self = serde_json::from_str(body)
            .map_err(|error| format!("the answer is not a diagnosis object: {error}"))?;
        proposal.check()?;
        Ok(proposal)
    }

    fn check(&self) -> Result<(), String> {
        if self.schema != DIAGNOSIS_SCHEMA {
            return Err(format!("schema must be {DIAGNOSIS_SCHEMA}"));
        }
        if !short(&self.summary, MAX_SUMMARY_BYTES) {
            return Err(format!(
                "summary must be 1 to {MAX_SUMMARY_BYTES} characters without control characters"
            ));
        }
        if self.hypotheses.is_empty() || self.hypotheses.len() > MAX_HYPOTHESES {
            return Err(format!("hypotheses must hold 1 to {MAX_HYPOTHESES} entries"));
        }
        let mut seen = BTreeSet::new();
        let mut total = 0.0;
        let mut falsifiers = 0;
        for hypothesis in &self.hypotheses {
            if !seen.insert(hypothesis.mechanism) {
                return Err("a mechanism appears twice".to_owned());
            }
            if !hypothesis.belief.is_finite() || !(0.0..=1.0).contains(&hypothesis.belief) {
                return Err("belief must be a number between 0 and 1".to_owned());
            }
            total += hypothesis.belief;
            if !short(&hypothesis.explanation, MAX_EXPLANATION_BYTES) {
                return Err(format!("explanation must be 1 to {MAX_EXPLANATION_BYTES} characters"));
            }
            for list in [&hypothesis.supporting, &hypothesis.contradicting] {
                if list.len() > MAX_IDS || !list.iter().all(|id| id_syntax(id)) {
                    return Err(format!("evidence lists hold at most {MAX_IDS} well-formed ids"));
                }
            }
            for falsifier in &hypothesis.falsifiers {
                falsifiers += 1;
                if !predicts(hypothesis.mechanism, falsifier.fact) {
                    return Err(format!(
                        "{} does not predict {}",
                        hypothesis.mechanism.as_str(),
                        crate::evidence::fact_name(falsifier.fact)
                    ));
                }
                if !probe_facts(&falsifier.probe).contains(&falsifier.fact) {
                    return Err(format!(
                        "probe {} does not observe {}",
                        falsifier.probe.chars().take(32).collect::<String>(),
                        crate::evidence::fact_name(falsifier.fact)
                    ));
                }
                if falsifier.target.as_deref().is_some_and(|target| !id_syntax(target)) {
                    return Err("a falsifier target is not a well-formed id".to_owned());
                }
            }
        }
        if total > 1.0 + 1e-6 {
            return Err("the beliefs of the hypotheses add up to more than 1".to_owned());
        }
        if falsifiers > MAX_FALSIFIERS {
            return Err(format!("at most {MAX_FALSIFIERS} falsifiers are allowed in all"));
        }
        if self.quotes.len() > MAX_QUOTES {
            return Err(format!("at most {MAX_QUOTES} quotes are allowed"));
        }
        for quote in &self.quotes {
            if !id_syntax(&quote.evidence) || !id_syntax(&quote.name) || !quote.value.is_finite() {
                return Err(
                    "a quote needs an evidence id, a measure name and a finite value".to_owned()
                );
            }
        }
        for list in [&self.unknowns, &self.not_examined] {
            if list.len() > MAX_LISTED || !list.iter().all(|item| optional_short(item)) {
                return Err(format!(
                    "unknowns and not_examined hold at most {MAX_LISTED} short entries"
                ));
            }
        }
        Ok(())
    }

    pub fn cited(&self) -> Vec<String> {
        let mut ids = BTreeSet::new();
        for hypothesis in &self.hypotheses {
            ids.extend(hypothesis.supporting.iter().cloned());
            ids.extend(hypothesis.contradicting.iter().cloned());
        }
        ids.extend(self.quotes.iter().map(|quote| quote.evidence.clone()));
        ids.into_iter().collect()
    }

    pub fn falsifiers(&self) -> Vec<(usize, &Falsifier)> {
        self.hypotheses
            .iter()
            .enumerate()
            .flat_map(|(index, hypothesis)| hypothesis.falsifiers.iter().map(move |f| (index, f)))
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "outcome", content = "reason", rename_all = "snake_case")]
pub enum FalsifierOutcome {
    Held,
    Contradicted,
    NotRun(String),
}

impl FalsifierOutcome {
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Held => "held",
            Self::Contradicted => "contradicted",
            Self::NotRun(_) => "not_run",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FalsifierResult {
    pub probe: String,
    pub target: Option<String>,
    pub fact: Fact,
    #[serde(flatten)]
    pub outcome: FalsifierOutcome,
    pub evidence: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Hypothesis {
    pub rank: usize,
    pub mechanism: Mechanism,
    pub belief: f64,
    pub stated_belief: f64,
    pub explanation: String,
    pub supporting: Vec<String>,
    pub contradicting: Vec<String>,
    pub falsifiers: Vec<FalsifierResult>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Diagnosis {
    pub schema: u32,
    pub case_id: String,
    pub summary: String,
    pub confidence: Confidence,
    pub stated_confidence: Confidence,
    pub hypotheses: Vec<Hypothesis>,
    pub unknowns: Vec<String>,
    pub not_examined: Vec<String>,
}

impl Diagnosis {
    pub fn leading(&self) -> Option<&Hypothesis> {
        self.hypotheses.first()
    }
}

#[cfg(test)]
mod tests {
    use sysora_cognition::{Fact, Mechanism};

    use super::{Confidence, MAX_ANSWER_BYTES, Proposal, predicts, probe_facts};

    fn good() -> String {
        r#"{"schema":1,"summary":"The control group is at its memory limit.","confidence":"medium",
        "hypotheses":[{"mechanism":"memory_cgroup_limit","belief":0.7,"explanation":"memory sits at the limit",
        "supporting":["fact:cgroup_memory_near_limit"],"contradicting":[],
        "falsifiers":[{"probe":"cgroup_stats","target":"cgroup","fact":"cgroup_memory_events"}]}],
        "quotes":[{"evidence":"case:summary","name":"leading_belief","value":0.62}],
        "unknowns":["what grew"],"not_examined":[]}"#
            .to_owned()
    }

    #[test]
    fn a_well_formed_diagnosis_parses_and_lists_what_it_cites() {
        let proposal = Proposal::parse(&good()).unwrap();
        assert_eq!(proposal.hypotheses[0].mechanism, Mechanism::MemoryCgroupLimit);
        assert_eq!(proposal.cited(), ["case:summary", "fact:cgroup_memory_near_limit"]);
        assert_eq!(proposal.falsifiers().len(), 1);
    }

    #[test]
    fn a_fenced_answer_is_accepted_and_anything_else_around_it_is_not() {
        let fenced = format!("```json\n{}\n```", good());
        assert!(Proposal::parse(&fenced).is_ok());
        assert!(Proposal::parse(&format!("Here you go: {}", good())).is_err());
    }

    #[test]
    fn every_schema_violation_is_refused() {
        let cases = [
            good().replace("\"schema\":1", "\"schema\":2"),
            good().replace("\"belief\":0.7", "\"belief\":1.5"),
            good().replace("\"belief\":0.7", "\"belief\":-0.1"),
            good().replace("memory_cgroup_limit", "a_made_up_mechanism"),
            good().replace("\"confidence\":\"medium\"", "\"confidence\":\"certain\""),
            good().replace(
                "\"summary\":\"The control group is at its memory limit.\"",
                "\"summary\":\"\"",
            ),
            good().replace("\"unknowns\"", "\"extra\":1,\"unknowns\""),
            good().replace("cgroup_memory_events", "host_memory_low"),
            good().replace("\"probe\":\"cgroup_stats\"", "\"probe\":\"host_memory\""),
            good().replace("fact:cgroup_memory_near_limit", "Fact:Bad Id"),
            good().replace("\"value\":0.62", "\"value\":\"high\""),
            "[]".to_owned(),
            "null".to_owned(),
            String::new(),
        ];
        for text in cases {
            assert!(Proposal::parse(&text).is_err(), "{text}");
        }
    }

    #[test]
    fn beliefs_may_not_add_up_to_more_than_one_and_mechanisms_may_not_repeat() {
        let two = r#"{"schema":1,"summary":"x","confidence":"low","hypotheses":[
        {"mechanism":"disk_space_exhaustion","belief":0.7,"explanation":"a"},
        {"mechanism":"inode_exhaustion","belief":0.6,"explanation":"b"}]}"#;
        assert!(Proposal::parse(two).is_err());
        let repeated =
            two.replace("inode_exhaustion", "disk_space_exhaustion").replace("0.6", "0.2");
        assert!(Proposal::parse(&repeated).is_err());
    }

    #[test]
    fn size_limits_hold() {
        let long = "x".repeat(700);
        assert!(
            Proposal::parse(&good().replace("The control group is at its memory limit.", &long))
                .is_err()
        );
        let many = good().replace(
            "\"falsifiers\":[{\"probe\":\"cgroup_stats\",\"target\":\"cgroup\",\"fact\":\"cgroup_memory_events\"}]",
            &format!("\"falsifiers\":[{}]", ["{\"probe\":\"cgroup_stats\",\"fact\":\"cgroup_memory_events\"}"; 5].join(",")),
        );
        assert!(Proposal::parse(&many).is_err());
        assert!(Proposal::parse(&"{".repeat(9_000)).is_err());
    }

    #[test]
    fn the_size_check_and_the_prediction_check_each_refuse_an_answer_that_is_otherwise_valid() {
        assert!(Proposal::parse(&good()).is_ok());
        let padded = good().replacen('{', &format!("{{{}", " ".repeat(MAX_ANSWER_BYTES)), 1);
        assert!(Proposal::parse(&padded).unwrap_err().contains("longer than"));
        let unpredicted = good().replace("cgroup_memory_events", "cgroup_cpu_pressure");
        assert!(Proposal::parse(&unpredicted).unwrap_err().contains("does not predict"));
    }

    #[test]
    fn a_probe_only_offers_the_facts_it_observes_and_a_mechanism_only_predicts_its_own() {
        assert!(probe_facts("cgroup_stats").contains(&Fact::CgroupMemoryEvents));
        assert!(!probe_facts("host_memory").contains(&Fact::CgroupMemoryEvents));
        assert_eq!(probe_facts("not_a_probe"), Vec::<Fact>::new());
        assert!(predicts(Mechanism::MemoryCgroupLimit, Fact::CgroupMemoryNearLimit));
        assert!(!predicts(Mechanism::MemoryCgroupLimit, Fact::HostMemoryLow));
        assert!(!predicts(Mechanism::Undetermined, Fact::FilesystemFull));
    }

    #[test]
    fn the_confidence_label_follows_the_belief() {
        assert_eq!(Confidence::of_belief(0.9), Confidence::High);
        assert_eq!(Confidence::of_belief(0.7), Confidence::Medium);
        assert_eq!(Confidence::of_belief(0.45), Confidence::Low);
        assert_eq!(Confidence::of_belief(0.1), Confidence::Undetermined);
        assert!(Confidence::High > Confidence::Low);
    }
}
