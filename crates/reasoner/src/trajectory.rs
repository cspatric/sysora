use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use sysora_harness::{State, Terminal, ToolResult};
use sysora_policy::format_utc;
use sysora_redact::Redactor;
use sysora_telemetry::Timestamp;

use crate::error::ReasonerError;
use crate::evidence::numeric;
use crate::report::Report;
use crate::role::{ROLE_NAME, Role};

pub const TRAJECTORY_SCHEMA: u32 = 1;
pub const MAX_EVENTS: usize = 1_000;
pub const MAX_LINE_BYTES: usize = 1_048_576;
const MAX_EXCERPT_CHARS: usize = 4_096;
const MAX_FIELD_CHARS: usize = 65_536;
const MAX_LABEL_CHARS: usize = 256;
const MAX_DEPTH: usize = 10;
const MAX_NODES: usize = 5_000;
const MAX_ID_CHARS: usize = 128;
const UNKNOWN: &str = "unknown";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Lab,
    Real,
    Synthetic,
}

impl Source {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Lab => "lab",
            Self::Real => "real",
            Self::Synthetic => "synthetic",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Terms {
    OpenWeightsPermissive,
    OpenWeightsRestricted,
    HostedForbidsTraining,
    OperatorOwn,
    Unknown,
}

impl Terms {
    pub const fn name(self) -> &'static str {
        match self {
            Self::OpenWeightsPermissive => "open-weights-permissive",
            Self::OpenWeightsRestricted => "open-weights-restricted",
            Self::HostedForbidsTraining => "hosted-forbids-training",
            Self::OperatorOwn => "operator-own",
            Self::Unknown => UNKNOWN,
        }
    }
}

#[derive(Debug)]
pub struct Export<'a> {
    pub report: &'a Report,
    pub state: &'a State,
    pub role: &'a Role,
    pub source: Source,
    pub terms: Terms,
    pub created_at: Timestamp,
}

fn sha256_hex(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().fold(String::with_capacity(64), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

fn truncate(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

fn plain(text: &str, first: fn(char) -> bool, rest: fn(char) -> bool) -> String {
    let mapped: String =
        text.chars().map(|character| if rest(character) { character } else { '-' }).collect();
    let mut name =
        if mapped.chars().next().is_some_and(first) { mapped } else { format!("x{mapped}") };
    name.truncate(MAX_ID_CHARS);
    name
}

fn identifier(text: &str) -> String {
    plain(
        text,
        |c| c.is_ascii_alphanumeric(),
        |c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'),
    )
}

fn tool_name(text: &str) -> String {
    plain(
        text,
        |c| c.is_ascii_alphabetic(),
        |c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-'),
    )
}

struct Scrub<'a> {
    redactor: &'a Redactor,
    counts: BTreeMap<String, u64>,
}

impl<'a> Scrub<'a> {
    fn new(redactor: &'a Redactor) -> Self {
        Self { redactor, counts: BTreeMap::new() }
    }

    fn text(&mut self, text: &str, limit: usize) -> String {
        let redacted = self.redactor.redact(text);
        for (kind, count) in redacted.report.iter() {
            let slot = self.counts.entry(kind.name().replace('_', "-")).or_insert(0);
            *slot = slot.saturating_add(count);
        }
        truncate(&redacted.text, limit)
    }

    fn value(&mut self, value: &Value, depth: usize, nodes: &mut usize) -> Value {
        if *nodes == 0 {
            return Value::Null;
        }
        *nodes -= 1;
        match value {
            Value::String(text) => Value::String(self.text(text, MAX_FIELD_CHARS)),
            Value::Array(items) if depth < MAX_DEPTH => {
                Value::Array(items.iter().map(|item| self.value(item, depth + 1, nodes)).collect())
            }
            Value::Object(entries) if depth < MAX_DEPTH => {
                let mut map = Map::new();
                for (key, item) in entries {
                    map.insert(truncate(key, MAX_LABEL_CHARS), self.value(item, depth + 1, nodes));
                }
                Value::Object(map)
            }
            Value::Array(_) | Value::Object(_) => Value::String("[truncated]".to_owned()),
            other => other.clone(),
        }
    }

    fn object(&mut self, value: &Value) -> Value {
        let mut nodes = MAX_NODES;
        match self.value(value, 0, &mut nodes) {
            object @ Value::Object(_) => object,
            other => json!({ "value": other }),
        }
    }
}

fn message(role: &str, content: &str, scrub: &mut Scrub<'_>) -> Value {
    json!({"type": "message", "role": role, "content": scrub.text(content, MAX_FIELD_CHARS)})
}

fn unique(used: &mut BTreeSet<String>, wanted: &str) -> String {
    let mut name = wanted.to_owned();
    let mut counter = 1_u32;
    while !used.insert(name.clone()) {
        counter += 1;
        name = format!("{wanted}-{counter}");
    }
    name
}

fn events(state: &State, role: &Role, scrub: &mut Scrub<'_>) -> Vec<Value> {
    let mut list =
        vec![message("system", &role.instructions, scrub), message("user", &state.goal, scrub)];
    let mut used = BTreeSet::new();
    for reply in &state.replies {
        if !reply.text.trim().is_empty() {
            list.push(message("assistant", &reply.text, scrub));
        }
        for call in &reply.calls {
            let id = unique(&mut used, &identifier(&call.id));
            list.push(json!({
                "type": "tool_call",
                "id": id,
                "name": tool_name(&call.tool),
                "arguments": scrub.object(&call.arguments),
            }));
            match state.results.get(&call.id) {
                Some((_, ToolResult::Ok { value, .. })) => {
                    let text = scrub.text(&value.to_string(), usize::MAX);
                    let excerpt = truncate(&text, MAX_EXCERPT_CHARS);
                    list.push(json!({
                        "type": "observation",
                        "call_id": id,
                        "sha256": sha256_hex(&text),
                        "bytes": text.len(),
                        "truncated": excerpt.len() < text.len(),
                        "excerpt": excerpt,
                    }));
                }
                Some((_, ToolResult::Error { kind, message })) => list.push(json!({
                    "type": "error",
                    "kind": identifier(kind),
                    "message": scrub.text(message, MAX_FIELD_CHARS),
                })),
                _ => {}
            }
        }
    }
    if list.len() > MAX_EVENTS {
        list.truncate(MAX_EVENTS - 1);
        list.push(json!({
            "type": "error",
            "kind": "events-truncated",
            "message": "the session had more events than a trajectory record holds",
        }));
    }
    list
}

fn verdict(report: &Report) -> &'static str {
    match report.verification.as_ref().map(|check| check.verdict.as_str()) {
        Some("pass") => "accept",
        Some("fail") => "reject",
        Some("inconclusive") => "inconclusive",
        _ => "none",
    }
}

fn reports(report: &Report, scrub: &mut Scrub<'_>) -> Vec<Value> {
    let mut list = Vec::new();
    if let Some(check) = &report.verification {
        let content = serde_json::to_string(check).unwrap_or_default();
        list.push(
            json!({"kind": "verification", "content": scrub.text(&content, MAX_FIELD_CHARS)}),
        );
    }
    let (kind, content) = match (&report.diagnosis, &report.escalation) {
        (Some(diagnosis), None) => ("diagnosis", serde_json::to_string(diagnosis)),
        (_, Some(escalation)) => ("escalation", serde_json::to_string(escalation)),
        (None, None) => return list,
    };
    list.push(json!({
        "kind": kind,
        "content": scrub.text(&content.unwrap_or_default(), MAX_FIELD_CHARS),
    }));
    list
}

pub fn append(path: &Path, line: &str) -> Result<(), ReasonerError> {
    let fail = |what: &str, error: &std::io::Error| {
        ReasonerError::Trajectory(format!("cannot {what} {}: {}", path.display(), error.kind()))
    };
    if line.contains('\n') {
        return Err(ReasonerError::Trajectory("a record holds more than one line".to_owned()));
    }
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.file_type().is_file() => {
            return Err(ReasonerError::Trajectory(format!(
                "{} is not a regular file, so nothing was written",
                path.display()
            )));
        }
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(fail("inspect", &error)),
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
        .map_err(|error| fail("open", &error))?;
    let mut text = String::with_capacity(line.len() + 1);
    text.push_str(line);
    text.push('\n');
    file.write_all(text.as_bytes()).map_err(|error| fail("write", &error))
}

fn catalog_hash(role: &Role) -> String {
    let mut tools = role.tools.clone();
    tools.sort();
    sha256_hex(&format!("{}\n--\n{}", tools.join("\n"), role.instructions))
}

pub fn line(export: &Export<'_>, redactor: &Redactor) -> Result<String, ReasonerError> {
    let Export { report, state, role, source, terms, created_at } = export;
    let mut scrub = Scrub::new(redactor);
    let events = events(state, role, &mut scrub);
    let final_answer = match &state.terminal {
        Some(Terminal::Finished { answer, .. }) => {
            Value::String(scrub.text(answer, MAX_FIELD_CHARS))
        }
        _ => Value::Null,
    };
    let reports = reports(report, &mut scrub);
    let model = report.model.model.clone().unwrap_or_else(|| UNKNOWN.to_owned());
    let provider = report.model.provider.clone().unwrap_or_else(|| UNKNOWN.to_owned());
    let verdict = verdict(report);
    let model = truncate(&scrub.text(&model, MAX_LABEL_CHARS), MAX_LABEL_CHARS);
    let provider = truncate(&scrub.text(&provider, MAX_LABEL_CHARS), MAX_LABEL_CHARS);
    let record = json!({
        "schema": TRAJECTORY_SCHEMA,
        "id": identifier(&format!("traj-{}", report.session)),
        "identity": {
            "role": ROLE_NAME,
            "model": model,
            "provider": provider,
            "harness_version": env!("CARGO_PKG_VERSION"),
            "tool_catalog_hash": catalog_hash(role),
            "seed": Value::Null,
            "task_id": identifier(&report.case_id),
            "created_at": format_utc(*created_at),
        },
        "events": events,
        "outputs": {"final_answer": final_answer, "patches": [], "reports": reports},
        "outcomes": {
            "tests_before": Value::Null,
            "tests_after": Value::Null,
            "regression": Value::Null,
            "patch_applied": Value::Null,
            "verifier_verdict": verdict,
            "human_acceptance": "none",
            "verified": matches!(verdict, "accept" | "reject"),
        },
        "cost": {
            "input_tokens": report.model.input_tokens,
            "output_tokens": report.model.output_tokens,
            "tool_calls": report.spent.tool_calls,
            "wall_seconds": numeric(report.spent.wall_ms) / 1_000.0,
        },
        "provenance": {
            "repository": Value::Null,
            "incident": {"id": identifier(&report.case_id), "source": source.name()},
            "producer": {"model": model, "terms": terms.name()},
        },
        "redaction": {"applied": true, "replacements": scrub.counts},
    });
    let line = serde_json::to_string(&record)
        .map_err(|error| ReasonerError::Trajectory(error.to_string()))?;
    if line.len() > MAX_LINE_BYTES {
        return Err(ReasonerError::Trajectory(format!(
            "the record is {} bytes and a line holds at most {MAX_LINE_BYTES}",
            line.len()
        )));
    }
    Ok(line)
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use sysora_harness::{ModelCall, Replies, State, Terminal, ToolResult};
    use sysora_redact::PrivacySettings;
    use sysora_telemetry::Timestamp;

    use super::{Export, MAX_EVENTS, Source, Terms, append, line, sha256_hex};
    use crate::context::redactor;
    use crate::report::{
        CheckView, ContextSummary, ModelSummary, REPORT_SCHEMA, Report, Spend, Status,
        VerificationSummary,
    };
    use crate::role::Role;

    const KEY: &str = "AKIAIOSFODNN7EXAMPLE";
    const MAIL: &str = "ops@example.com";
    const ADDRESS: &str = "192.0.2.44";

    fn verification(verdict: &str) -> VerificationSummary {
        VerificationSummary {
            verdict: verdict.to_owned(),
            attempts: 1,
            claims_total: 2,
            claims_unsupported: 0,
            checks: vec![CheckView {
                name: "support".to_owned(),
                outcome: "pass".to_owned(),
                detail: "every claim cites evidence".to_owned(),
            }],
        }
    }

    fn report(verdict: Option<&str>) -> Report {
        Report {
            schema: REPORT_SCHEMA,
            case_id: "incident 7".to_owned(),
            session: "reason-incident-7".to_owned(),
            status: if verdict == Some("pass") { Status::Verified } else { Status::Escalated },
            verified: verdict == Some("pass"),
            diagnosis: None,
            verification: verdict.map(verification),
            escalation: None,
            probes: Vec::new(),
            spent: Spend { tool_calls: 2, wall_ms: 1_500, ..Spend::default() },
            model: ModelSummary {
                provider: Some("local".to_owned()),
                model: Some("model-1".to_owned()),
                input_tokens: 900,
                output_tokens: 80,
                ..ModelSummary::default()
            },
            context: ContextSummary::default(),
        }
    }

    fn call(id: &str, tool: &str, arguments: Value) -> ModelCall {
        ModelCall { id: id.to_owned(), tool: tool.to_owned(), arguments }
    }

    fn state() -> State {
        let mut state = State {
            goal: format!("diagnose the host {ADDRESS}"),
            role: "reasoner".to_owned(),
            ..State::default()
        };
        state.replies.push(Replies {
            step: 1,
            text: format!("I will read the case. Contact {MAIL} if it fails."),
            calls: vec![call("c1", "case.read", json!({"section": "summary", "note": KEY}))],
        });
        state.results.insert(
            "c1".to_owned(),
            (
                "case.read".to_owned(),
                ToolResult::Ok {
                    value: json!({"leading": "memory_cgroup_limit"}),
                    evidence: Vec::new(),
                    tainted: Vec::new(),
                },
            ),
        );
        state.replies.push(Replies {
            step: 2,
            text: String::new(),
            calls: vec![call("c2", "finish", json!({"answer": "done"}))],
        });
        state.terminal = Some(Terminal::Finished {
            answer: format!("held by {KEY}"),
            verdict: "pass".to_owned(),
            citations: Vec::new(),
        });
        state
    }

    fn export(state: &State, report: &Report) -> Result<Value, crate::error::ReasonerError> {
        let role = Role::reasoner();
        let redactor = redactor(&PrivacySettings::default()).unwrap();
        let export = Export {
            report,
            state,
            role: &role,
            source: Source::Synthetic,
            terms: Terms::Unknown,
            created_at: Timestamp::from_unix_millis(1_800_000_000_000),
        };
        line(&export, &redactor).map(|text| serde_json::from_str(&text).unwrap())
    }

    fn types(record: &Value) -> Vec<String> {
        record["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|event| {
                let kind = event["type"].as_str().unwrap();
                match event["role"].as_str() {
                    Some(role) => format!("{kind}:{role}"),
                    None => kind.to_owned(),
                }
            })
            .collect()
    }

    #[test]
    fn a_record_has_the_shape_the_python_reader_expects_and_its_events_keep_the_order() {
        let record = export(&state(), &report(Some("pass"))).unwrap();
        assert_eq!(record["schema"], 1);
        assert_eq!(record["identity"]["role"], "reasoner");
        assert_eq!(record["identity"]["model"], "model-1");
        assert_eq!(record["identity"]["provider"], "local");
        assert_eq!(record["identity"]["task_id"], "incident-7");
        assert_eq!(record["identity"]["created_at"], "2027-01-15T08:00:00Z");
        let hash = record["identity"]["tool_catalog_hash"].as_str().unwrap();
        assert_eq!(hash.len(), 64);
        assert!(hash.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
        assert_eq!(
            types(&record),
            [
                "message:system",
                "message:user",
                "message:assistant",
                "tool_call",
                "observation",
                "tool_call"
            ]
        );
        assert_eq!(record["events"][5]["name"], "finish");
        assert_eq!(record["cost"]["tool_calls"], 2);
        assert!((record["cost"]["wall_seconds"].as_f64().unwrap() - 1.5).abs() < 1e-9);
        assert_eq!(record["provenance"]["incident"]["source"], "synthetic");
        assert_eq!(record["provenance"]["producer"]["terms"], "unknown");
        assert_eq!(record["provenance"]["repository"], Value::Null);
    }

    #[test]
    fn secrets_are_replaced_in_every_text_field_and_the_replacements_are_counted() {
        let record = export(&state(), &report(Some("pass"))).unwrap();
        let text = record.to_string();
        for secret in [KEY, MAIL, ADDRESS] {
            assert!(!text.contains(secret), "{secret} survived the export");
        }
        assert_eq!(record["redaction"]["applied"], true);
        let counts = record["redaction"]["replacements"].as_object().unwrap();
        for kind in ["cloud-key", "email", "ip-address"] {
            assert!(counts[kind].as_u64().unwrap() >= 1, "no {kind} replacement was counted");
        }
        assert!(counts.keys().all(|name| !name.contains('_')));
    }

    #[test]
    fn an_observation_is_hashed_whole_and_its_excerpt_is_cut_at_the_limit() {
        let mut long = state();
        let big = "x".repeat(10_000);
        long.results.insert(
            "c1".to_owned(),
            (
                "case.read".to_owned(),
                ToolResult::Ok { value: json!(big), evidence: Vec::new(), tainted: Vec::new() },
            ),
        );
        let record = export(&long, &report(Some("pass"))).unwrap();
        let observation = &record["events"][4];
        assert_eq!(observation["type"], "observation");
        assert_eq!(observation["truncated"], true);
        assert_eq!(observation["excerpt"].as_str().unwrap().chars().count(), 4_096);
        let whole = json!(big).to_string();
        assert_eq!(observation["bytes"], whole.len());
        let digest = Sha256::digest(whole.as_bytes());
        let hex = digest.iter().fold(String::new(), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        });
        assert_eq!(observation["sha256"], hex);
        assert_eq!(observation["call_id"], record["events"][3]["id"]);
    }

    #[test]
    fn a_tool_error_becomes_an_error_event_and_a_missing_result_gives_no_event() {
        let mut broken = state();
        broken.results.insert(
            "c1".to_owned(),
            (
                "case.read".to_owned(),
                ToolResult::Error { kind: "bad arguments".to_owned(), message: "no".to_owned() },
            ),
        );
        let record = export(&broken, &report(Some("pass"))).unwrap();
        assert_eq!(record["events"][4]["type"], "error");
        assert_eq!(record["events"][4]["kind"], "bad-arguments");
        broken.results.clear();
        let record = export(&broken, &report(Some("pass"))).unwrap();
        assert_eq!(
            types(&record),
            ["message:system", "message:user", "message:assistant", "tool_call", "tool_call"]
        );
    }

    #[test]
    fn call_ids_and_tool_names_are_made_plain_and_repeated_ids_are_kept_apart() {
        let mut odd = State::default();
        odd.replies.push(Replies {
            step: 1,
            text: String::new(),
            calls: vec![
                call("call 1", "tool name!", json!({})),
                call("call 1", "x", json!({})),
                call("", "9lives", json!({})),
            ],
        });
        let record = export(&odd, &report(None)).unwrap();
        let ids: Vec<&str> = record["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["type"] == "tool_call")
            .map(|event| event["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["call-1", "call-1-2", "x"]);
        assert_eq!(record["events"][2]["name"], "tool-name-");
        assert_eq!(record["events"][4]["name"], "x9lives");
    }

    #[test]
    fn the_verdict_of_the_checks_maps_to_the_verdict_python_knows_and_none_is_not_verified() {
        for (given, wanted, verified) in [
            (Some("pass"), "accept", true),
            (Some("fail"), "reject", true),
            (Some("inconclusive"), "inconclusive", false),
            (None, "none", false),
        ] {
            let record = export(&state(), &report(given)).unwrap();
            assert_eq!(record["outcomes"]["verifier_verdict"], wanted);
            assert_eq!(record["outcomes"]["verified"], verified);
            assert_eq!(record["outcomes"]["human_acceptance"], "none");
        }
    }

    #[test]
    fn a_session_with_more_events_than_a_record_holds_is_cut_and_says_so() {
        let mut busy = State::default();
        for step in 0..600_u32 {
            let id = format!("c{step}");
            busy.replies.push(Replies {
                step,
                text: String::new(),
                calls: vec![call(&id, "case.read", json!({}))],
            });
            busy.results.insert(
                id,
                (
                    "case.read".to_owned(),
                    ToolResult::Ok { value: json!(1), evidence: Vec::new(), tainted: Vec::new() },
                ),
            );
        }
        let record = export(&busy, &report(None)).unwrap();
        let events = record["events"].as_array().unwrap();
        assert_eq!(events.len(), MAX_EVENTS);
        assert_eq!(events[MAX_EVENTS - 1]["kind"], "events-truncated");
    }

    #[test]
    fn a_record_that_cannot_fit_one_line_is_refused_not_cut_silently() {
        let mut huge = State::default();
        for step in 0..40_u32 {
            huge.replies.push(Replies { step, text: "y".repeat(60_000), calls: Vec::new() });
        }
        assert!(export(&huge, &report(None)).is_err());
    }

    #[test]
    fn the_catalog_hash_follows_the_tools_and_the_instructions_of_the_role() {
        let mut role = Role::reasoner();
        let first = super::catalog_hash(&role);
        assert_eq!(first, super::catalog_hash(&role));
        role.instructions.push_str(" more");
        assert_ne!(first, super::catalog_hash(&role));
    }

    #[test]
    fn appending_creates_a_private_file_and_adds_one_line_at_a_time() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trajectories.jsonl");
        append(&path, "{\"a\":1}").unwrap();
        append(&path, "{\"b\":2}").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"a\":1}\n{\"b\":2}\n");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn appending_refuses_a_symlink_a_directory_and_a_record_of_two_lines() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("elsewhere.jsonl");
        std::fs::write(&target, "kept\n").unwrap();
        let link = dir.path().join("link.jsonl");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(append(&link, "{}").is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "kept\n");
        assert!(append(dir.path(), "{}").is_err());
        assert!(append(&dir.path().join("two.jsonl"), "{}\n{}").is_err());
        assert!(!dir.path().join("two.jsonl").exists());
    }

    #[test]
    fn the_hash_is_sha256_in_lowercase_hexadecimal() {
        assert_eq!(
            sha256_hex("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
