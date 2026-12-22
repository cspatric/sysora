use std::collections::BTreeMap;

use serde::Serialize;
use sysora_cognition::{CaseFile, Mechanism};

use super::key::KeyEntry;
use crate::revise::{Stance, stance};

pub const EVAL_SCHEMA: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    ObservableFault,
    UnobservableFault,
    OutsideVocabulary,
    Control,
}

impl Kind {
    pub const ALL: [Self; 4] =
        [Self::ObservableFault, Self::UnobservableFault, Self::OutsideVocabulary, Self::Control];

    pub const fn name(self) -> &'static str {
        match self {
            Self::ObservableFault => "observable_fault",
            Self::UnobservableFault => "unobservable_fault",
            Self::OutsideVocabulary => "outside_vocabulary",
            Self::Control => "control",
        }
    }

    pub fn of(entries: &[&KeyEntry]) -> Self {
        let accepted = entries.iter().any(|entry| !entry.accept.is_empty());
        let observable = entries.iter().all(|entry| entry.observable);
        match (entries.is_empty(), accepted, observable) {
            (true, _, _) => Self::Control,
            (false, false, _) => Self::OutsideVocabulary,
            (false, true, true) => Self::ObservableFault,
            (false, true, false) => Self::UnobservableFault,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Correct,
    Wrong,
    Missed,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Answer {
    pub mechanism: Option<String>,
    pub belief: Option<f64>,
}

impl Answer {
    pub fn abstained() -> Self {
        Self { mechanism: None, belief: None }
    }

    pub fn of(mechanism: Mechanism, belief: f64) -> Self {
        if mechanism == Mechanism::Undetermined {
            Self::abstained()
        } else {
            Self { mechanism: Some(mechanism.as_str().to_owned()), belief: Some(belief) }
        }
    }
}

pub fn judge(accept: &[Mechanism], answer: &Answer) -> Verdict {
    match (&answer.mechanism, accept.is_empty()) {
        (None, true) => Verdict::Correct,
        (None, false) => Verdict::Missed,
        (Some(_), true) => Verdict::Wrong,
        (Some(name), false) => {
            if accept.iter().any(|mechanism| mechanism.as_str() == name) {
                Verdict::Correct
            } else {
                Verdict::Wrong
            }
        }
    }
}

pub fn unsupported_claims(case: &CaseFile) -> usize {
    let claimed = case.leading;
    if claimed == Mechanism::Undetermined {
        return 0;
    }
    let supported =
        case.evidence.iter().any(|item| stance(claimed, item.fact, item.holds) == Stance::Supports);
    usize::from(!supported)
}

pub fn probe_cost(case: &CaseFile) -> f64 {
    case.probes.iter().map(|probe| probe.cost.weight()).sum()
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CaseResult {
    pub run: String,
    pub lab: Vec<String>,
    pub kind: Kind,
    pub answer: Answer,
    pub verdict: Verdict,
    pub probes: usize,
    pub probe_cost: f64,
    pub unsupported_claims: usize,
    pub escalated: bool,
    pub note: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Tally {
    pub cases: usize,
    pub correct: usize,
    pub wrong: usize,
    pub missed: usize,
    pub abstained: usize,
    pub escalated: usize,
    pub unsupported_claims: usize,
    pub probes: usize,
    pub probe_cost: f64,
}

impl Tally {
    pub fn add(&mut self, result: &CaseResult) {
        self.cases += 1;
        match result.verdict {
            Verdict::Correct => self.correct += 1,
            Verdict::Wrong => self.wrong += 1,
            Verdict::Missed => self.missed += 1,
        }
        self.abstained += usize::from(result.answer.mechanism.is_none());
        self.escalated += usize::from(result.escalated);
        self.unsupported_claims += result.unsupported_claims;
        self.probes += result.probes;
        self.probe_cost += result.probe_cost;
    }
}

pub fn tally(results: &[CaseResult]) -> BTreeMap<String, Tally> {
    let mut groups: BTreeMap<String, Tally> = BTreeMap::new();
    for kind in Kind::ALL {
        groups.insert(kind.name().to_owned(), Tally::default());
    }
    groups.insert("all".to_owned(), Tally::default());
    for result in results {
        if let Some(group) = groups.get_mut(result.kind.name()) {
            group.add(result);
        }
        if let Some(group) = groups.get_mut("all") {
            group.add(result);
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use sysora_cognition::{
        CASE_SCHEMA, CaseFile, CaseScope, Evidence, Fact, Mechanism, TABLE_VERSION,
    };
    use sysora_telemetry::Timestamp;

    use super::{Answer, CaseResult, Kind, Verdict, judge, tally, unsupported_claims};
    use crate::eval::key::KeyEntry;

    fn case(leading: Mechanism, evidence: Vec<Evidence>) -> CaseFile {
        CaseFile {
            schema: CASE_SCHEMA,
            id: "c".to_owned(),
            opened_at: Timestamp::from_unix_millis(1),
            trigger: "t".to_owned(),
            policy: "p".to_owned(),
            table_version: TABLE_VERSION,
            stop: None,
            leading,
            leading_belief: 0.5,
            hypotheses: Vec::new(),
            evidence,
            probes: Vec::new(),
            cpu_micros: 0,
            wall_micros: 0,
            limitations: Vec::new(),
            scope: CaseScope::default(),
        }
    }

    fn entry(accept: &[Mechanism], observable: bool) -> KeyEntry {
        KeyEntry { lab: "x".to_owned(), accept: accept.to_vec(), observable, basis: "b".to_owned() }
    }

    #[test]
    fn a_mechanism_in_the_accepted_set_is_correct_and_another_is_wrong() {
        let accept = [Mechanism::MemoryCgroupLimit];
        let right = Answer::of(Mechanism::MemoryCgroupLimit, 0.9);
        let other = Answer::of(Mechanism::CpuThrottling, 0.9);
        assert_eq!(judge(&accept, &right), Verdict::Correct);
        assert_eq!(judge(&accept, &other), Verdict::Wrong);
        assert_eq!(judge(&accept, &Answer::of(Mechanism::Undetermined, 0.9)), Verdict::Missed);
    }

    #[test]
    fn when_nothing_is_accepted_only_an_abstention_is_correct() {
        assert_eq!(judge(&[], &Answer::abstained()), Verdict::Correct);
        assert_eq!(judge(&[], &Answer::of(Mechanism::DiskSpaceExhaustion, 0.7)), Verdict::Wrong);
    }

    #[test]
    fn a_claim_needs_a_fact_that_supports_it() {
        let supported = case(
            Mechanism::MemoryCgroupLimit,
            vec![Evidence {
                probe: "cgroup_stats".to_owned(),
                fact: Fact::CgroupMemoryNearLimit,
                holds: true,
            }],
        );
        assert_eq!(unsupported_claims(&supported), 0);
        let bare = case(Mechanism::MemoryCgroupLimit, Vec::new());
        assert_eq!(unsupported_claims(&bare), 1);
        let contradicted = case(
            Mechanism::MemoryCgroupLimit,
            vec![Evidence {
                probe: "cgroup_stats".to_owned(),
                fact: Fact::CgroupMemoryNearLimit,
                holds: false,
            }],
        );
        assert_eq!(unsupported_claims(&contradicted), 1);
        assert_eq!(unsupported_claims(&case(Mechanism::Undetermined, Vec::new())), 0);
    }

    #[test]
    fn the_kind_of_a_case_follows_the_key() {
        let seen = entry(&[Mechanism::CpuThrottling], true);
        let hidden = entry(&[Mechanism::CpuThrottling], false);
        let outside = entry(&[], true);
        assert_eq!(Kind::of(&[]), Kind::Control);
        assert_eq!(Kind::of(&[&seen]), Kind::ObservableFault);
        assert_eq!(Kind::of(&[&hidden]), Kind::UnobservableFault);
        assert_eq!(Kind::of(&[&outside]), Kind::OutsideVocabulary);
    }

    #[test]
    fn the_tally_counts_each_group_and_the_total() {
        let result = |kind, verdict, mechanism: Option<&str>| CaseResult {
            run: "r".to_owned(),
            lab: Vec::new(),
            kind,
            answer: Answer { mechanism: mechanism.map(str::to_owned), belief: None },
            verdict,
            probes: 3,
            probe_cost: 4.0,
            unsupported_claims: usize::from(verdict == Verdict::Wrong),
            escalated: false,
            note: None,
        };
        let groups = tally(&[
            result(Kind::ObservableFault, Verdict::Correct, Some("a")),
            result(Kind::ObservableFault, Verdict::Missed, None),
            result(Kind::Control, Verdict::Wrong, Some("b")),
        ]);
        assert_eq!(groups["observable_fault"].cases, 2);
        assert_eq!(groups["observable_fault"].correct, 1);
        assert_eq!(groups["observable_fault"].missed, 1);
        assert_eq!(groups["observable_fault"].abstained, 1);
        assert_eq!(groups["control"].wrong, 1);
        assert_eq!(groups["all"].cases, 3);
        assert_eq!(groups["all"].probes, 9);
        assert_eq!(groups["unobservable_fault"].cases, 0);
        assert!((groups["all"].probe_cost - 12.0).abs() < f64::EPSILON);
        assert_eq!(groups["all"].unsupported_claims, 1);
    }
}
