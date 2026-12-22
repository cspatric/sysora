use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::io::{self, Write};
use std::path::PathBuf;
use std::time::Duration;

use serde::Serialize;
use sysora_agent::{Config, SinkConfig, StatusError, StatusFile};
use sysora_observers::{EvidenceWindow, Finding, Incident};
use sysora_telemetry::Timestamp;

use crate::args::{Format, IncidentsArgs};
use crate::history::{self, Folded, RecordsError, Step, Story};
use crate::render::{self, Table};
use crate::{CliError, Outcome};

struct Sources {
    files: Vec<PathBuf>,
    named: bool,
}

#[derive(Serialize)]
struct Detail<'a> {
    incident: &'a Incident,
    timeline: &'a [Step],
    timeline_dropped: u64,
    findings: &'a [Finding],
    findings_dropped: u64,
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    investigations: &'a [String],
}

pub(crate) fn execute(
    config: &Config,
    args: &IncidentsArgs,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<Outcome, CliError> {
    execute_at(config, args, Timestamp::now(), out, err)
}

fn execute_at(
    config: &Config,
    args: &IncidentsArgs,
    now: Timestamp,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let sources = sources(config, args)?;
    let mut known = history::fold(&sources.files, args.id.as_deref())?;
    let reported = live(config, &mut known, now, err)?;
    if known.skipped > 0 {
        writeln!(
            err,
            "note: {} lines of the records could not be read and were skipped",
            known.skipped
        )?;
    }
    if !reported && sources.files.is_empty() {
        writeln!(
            err,
            "note: there is nothing to read incidents from: no status file at {} and no records file",
            config.status.path.display()
        )?;
    }
    match &args.id {
        Some(id) => show(config, &sources, &known, id, args.format, out, err),
        None => list(&sources, &known, args, now, out, err),
    }
}

fn sources(config: &Config, args: &IncidentsArgs) -> Result<Sources, CliError> {
    let configured = args.records.is_empty();
    let paths: Vec<PathBuf> = if configured {
        config
            .sinks
            .iter()
            .filter_map(|sink| match sink {
                SinkConfig::File { path, .. } => Some(path.clone()),
                SinkConfig::Stdout {} => None,
            })
            .collect()
    } else {
        args.records.clone()
    };
    let mut files = Vec::new();
    for path in &paths {
        let found = history::record_files(path);
        if found.is_empty() && !configured {
            return Err(RecordsError {
                path: path.clone(),
                source: io::Error::new(
                    io::ErrorKind::NotFound,
                    "no such file, or not a regular file",
                ),
            }
            .into());
        }
        for file in found {
            if !files.contains(&file) {
                files.push(file);
            }
        }
    }
    Ok(Sources { files, named: !paths.is_empty() })
}

fn live(
    config: &Config,
    known: &mut Folded,
    now: Timestamp,
    err: &mut dyn Write,
) -> Result<bool, CliError> {
    if !config.status.enabled {
        return Ok(false);
    }
    let current = match StatusFile::new(&config.status.path).read() {
        Ok(current) => current,
        Err(StatusError::Read { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
            return Ok(false);
        }
        Err(error) => {
            writeln!(err, "note: the status file was not used: {}", crate::report(&error))?;
            return Ok(false);
        }
    };
    if !current.incidents.is_empty() && !current.liveness(now).is_alive() {
        writeln!(
            err,
            "note: the agent is not reporting, so the open incidents are the last ones it wrote"
        )?;
    }
    for incident in current.incidents {
        known.adopt(incident);
    }
    Ok(true)
}

fn listed(incident: &Incident, args: &IncidentsArgs, now: Timestamp) -> bool {
    match incident.resolved_at {
        None => true,
        Some(resolved) => {
            args.all || args.since.is_some_and(|window| now.duration_since(resolved) <= window)
        }
    }
}

fn lasted(incident: &Incident, now: Timestamp) -> Duration {
    incident.resolved_at.unwrap_or(now).duration_since(incident.opened_at)
}

fn list(
    sources: &Sources,
    known: &Folded,
    args: &IncidentsArgs,
    now: Timestamp,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let mut rows: Vec<&Incident> = known
        .incidents
        .values()
        .map(|story| &story.incident)
        .filter(|incident| listed(incident, args, now))
        .collect();
    rows.sort_by_key(|incident| Reverse(incident.opened_at.as_unix_millis()));
    let limit = usize::try_from(args.limit).unwrap_or(usize::MAX);
    let hidden = rows.len().saturating_sub(limit);
    rows.truncate(limit);
    if (args.all || args.since.is_some()) && sources.files.is_empty() {
        let reason = if sources.named {
            "the configured file sink has not been written yet"
        } else {
            "add a file sink to the configuration or pass --records PATH"
        };
        writeln!(
            err,
            "note: resolved incidents are only kept in a records file, and there is none: {reason}"
        )?;
    }
    match args.format {
        Format::Json => {
            serde_json::to_writer_pretty(&mut *out, &rows)?;
            writeln!(out)?;
        }
        Format::Text => write_list(out, &rows, args, now)?,
    }
    if hidden > 0 {
        writeln!(err, "note: {hidden} more not shown, raise --limit to see them")?;
    }
    Ok(Outcome::Success)
}

fn write_list(
    out: &mut dyn Write,
    rows: &[&Incident],
    args: &IncidentsArgs,
    now: Timestamp,
) -> io::Result<()> {
    if rows.is_empty() {
        let what = if args.all || args.since.is_some() { "incidents" } else { "open incidents" };
        return writeln!(out, "No {what}.");
    }
    let mut table =
        Table::new(&["ID", "DOMAIN", "SEVERITY", "PEAK", "STATE", "OPENED", "LASTED", "ACTIVE"]);
    for incident in rows {
        table.row(vec![
            incident.id.clone(),
            incident.domain.to_string(),
            incident.severity.to_string(),
            incident.peak_severity.to_string(),
            if incident.resolved_at.is_some() { "resolved" } else { "open" }.to_owned(),
            render::utc(incident.opened_at),
            render::duration(lasted(incident, now)),
            incident.active_count().to_string(),
        ]);
    }
    table.write(out, 0)
}

fn show(
    config: &Config,
    sources: &Sources,
    known: &Folded,
    id: &str,
    format: Format,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let Some(story) = known.incidents.get(id) else {
        return Err(CliError::UnknownIncident(id.to_owned()));
    };
    let incident = &story.incident;
    let ids: BTreeSet<String> =
        incident.members.iter().map(|member| member.finding.clone()).collect();
    let collected =
        history::findings_of(&sources.files, &ids, incident.opened_at, incident.resolved_at)?;
    if story.steps.is_empty() && collected.findings.is_empty() {
        writeln!(
            err,
            "note: no records of this incident were found, so only its current state is shown"
        )?;
    }
    let cases = sysora_agent::cases::summaries(&config.investigation.cases_dir, id);
    match format {
        Format::Json => {
            let detail = Detail {
                incident,
                timeline: &story.steps,
                timeline_dropped: story.steps_dropped,
                findings: &collected.findings,
                findings_dropped: collected.dropped,
                investigations: &cases,
            };
            serde_json::to_writer_pretty(&mut *out, &detail)?;
            writeln!(out)?;
        }
        Format::Text => {
            write_detail(out, story, &collected.findings, collected.dropped)?;
            for case in &cases {
                writeln!(out, "  case      {case}")?;
            }
        }
    }
    Ok(Outcome::Success)
}

fn write_detail(
    out: &mut dyn Write,
    story: &Story,
    findings: &[Finding],
    findings_dropped: u64,
) -> io::Result<()> {
    let incident = &story.incident;
    writeln!(out, "incident {}", incident.id)?;
    writeln!(out, "  domain    {}", incident.domain)?;
    match incident.resolved_at {
        Some(resolved) => writeln!(
            out,
            "  state     resolved at {} after {}",
            render::utc(resolved),
            render::duration(resolved.duration_since(incident.opened_at))
        )?,
        None => writeln!(out, "  state     open since {}", render::utc(incident.opened_at))?,
    }
    writeln!(
        out,
        "  severity  {} now, {} at its worst",
        incident.severity, incident.peak_severity
    )?;
    writeln!(
        out,
        "  members   {} seen, {} active",
        incident.members.len(),
        incident.active_count()
    )?;
    writeln!(out, "\nmembers")?;
    let mut table = Table::new(&["SEVERITY", "SINCE", "CLEARED", "TIMES", "FINDING", "SUMMARY"]);
    for member in &incident.members {
        table.row(vec![
            member.severity.to_string(),
            render::utc(member.since),
            member.cleared_at.map_or_else(|| "-".to_owned(), render::utc),
            member.occurrences.to_string(),
            member.finding.clone(),
            member.summary.clone(),
        ]);
    }
    table.write(out, 2)?;
    if !story.steps.is_empty() {
        writeln!(out, "\ntimeline")?;
        let mut table = Table::new(&["AT", "EVENT", "SEVERITY", "ACTIVE"]);
        for step in &story.steps {
            table.row(vec![
                render::utc(step.at),
                step.change.as_str().to_owned(),
                step.severity.to_string(),
                step.active.to_string(),
            ]);
        }
        table.write(out, 2)?;
        if story.steps_dropped > 0 {
            writeln!(out, "  {} later events are not listed", story.steps_dropped)?;
        }
    }
    if !findings.is_empty() {
        writeln!(out, "\nevidence")?;
        for finding in findings {
            write_finding(out, finding)?;
        }
        if findings_dropped > 0 {
            writeln!(out, "  {findings_dropped} more findings are not listed")?;
        }
    }
    Ok(())
}

fn write_finding(out: &mut dyn Write, finding: &Finding) -> io::Result<()> {
    writeln!(
        out,
        "  {}  {:<7}  {:<8}  {}",
        render::utc(finding.at),
        finding.phase.as_str(),
        finding.severity.as_str(),
        finding.id()
    )?;
    if !finding.evidence.is_empty() {
        let pairs: Vec<String> = finding
            .evidence
            .iter()
            .map(|(name, value)| format!("{name}={}", render::number(*value)))
            .collect();
        writeln!(out, "      {}", pairs.join(", "))?;
    }
    for window in &finding.windows {
        writeln!(out, "      {}", describe_window(window))?;
    }
    Ok(())
}

fn describe_window(window: &EvidenceWindow) -> String {
    let base = format!(
        "window of {} from {} to {}, {} points",
        window.subject,
        render::utc(window.from),
        render::utc(window.to),
        window.points
    );
    match &window.bounded_by {
        Some(interruption) => format!(
            "{base}, cut short by {} at {}",
            interruption.reason.as_str(),
            render::utc(interruption.at)
        ),
        None => base,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write as _;
    use std::time::Duration;

    use serde_json::Value;
    use sysora_agent::{Config, SinkConfig};
    use sysora_telemetry::Timestamp;

    use super::execute_at;
    use crate::args::{Format, IncidentsArgs};
    use crate::testing::{Host, at};
    use crate::{CliError, Outcome};

    const HIGH_THEN_RECOVERED: [(u64, u64); 2] = [(95, 6), (40, 20)];

    fn args() -> IncidentsArgs {
        IncidentsArgs {
            id: None,
            all: false,
            since: None,
            records: Vec::new(),
            limit: 50,
            format: Format::Text,
        }
    }

    fn run(
        config: &Config,
        args: &IncidentsArgs,
        now: Timestamp,
    ) -> Result<(String, String), CliError> {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let outcome = execute_at(config, args, now, &mut out, &mut err)?;
        assert_eq!(outcome, Outcome::Success);
        Ok((String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap()))
    }

    fn json(config: &Config, args: &IncidentsArgs, now: Timestamp) -> Value {
        let args = IncidentsArgs { format: Format::Json, ..args.clone() };
        let (out, _) = run(config, &args, now).unwrap();
        serde_json::from_str(&out).unwrap()
    }

    fn only_incident(config: &Config, now: Timestamp) -> String {
        let listed = json(config, &IncidentsArgs { all: true, ..args() }, now);
        let ids: Vec<&str> =
            listed.as_array().unwrap().iter().map(|row| row["id"].as_str().unwrap()).collect();
        assert_eq!(ids.len(), 1, "{ids:?}");
        ids[0].to_owned()
    }

    #[test]
    fn an_open_incident_is_listed_with_its_domain_severity_and_state() {
        let host = Host::new();
        let config = host.run_agent(&[(95, 6)]);
        let (out, err) = run(&config, &args(), at(6)).unwrap();
        assert_eq!(err, "");
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 2, "{out}");
        let header: Vec<&str> = lines[0].split_whitespace().collect();
        assert_eq!(
            header,
            ["ID", "DOMAIN", "SEVERITY", "PEAK", "STATE", "OPENED", "LASTED", "ACTIVE"]
        );
        let row: Vec<&str> = lines[1].split_whitespace().collect();
        assert!(row[0].starts_with("memory-"), "{out}");
        assert_eq!(&row[1..5], ["memory", "warning", "warning", "open"]);
        assert_eq!(row.last(), Some(&"1"));
    }

    #[test]
    fn resolved_incidents_need_all_or_a_window_that_reaches_their_resolution() {
        let host = Host::new();
        let config = host.run_agent(&HIGH_THEN_RECOVERED);
        let now = at(30);

        let (out, err) = run(&config, &args(), now).unwrap();
        assert_eq!((out.as_str(), err.as_str()), ("No open incidents.\n", ""));

        let (out, _) = run(&config, &IncidentsArgs { all: true, ..args() }, now).unwrap();
        assert!(out.contains("resolved"), "{out}");

        let wide = IncidentsArgs { since: Some(Duration::from_secs(600)), ..args() };
        assert!(run(&config, &wide, now).unwrap().0.contains("resolved"));

        let narrow = IncidentsArgs { since: Some(Duration::from_secs(5)), ..args() };
        assert_eq!(run(&config, &narrow, now).unwrap().0, "No incidents.\n");
    }

    #[test]
    fn the_detail_of_a_resolved_incident_has_its_members_timeline_and_evidence() {
        let host = Host::new();
        let config = host.run_agent(&HIGH_THEN_RECOVERED);
        let id = only_incident(&config, at(30));
        let (out, err) =
            run(&config, &IncidentsArgs { id: Some(id.clone()), ..args() }, at(30)).unwrap();
        assert_eq!(err, "");
        assert!(out.starts_with(&format!("incident {id}\n")), "{out}");
        for expected in [
            "  domain    memory",
            "  state     resolved at ",
            "  severity  ",
            "\nmembers\n",
            "memory.high_usage",
            "\ntimeline\n",
            "opened",
            "resolved",
            "\nevidence\n",
            "raised",
            "cleared",
            "value=",
            "threshold=",
        ] {
            assert!(out.contains(expected), "missing {expected:?} in\n{out}");
        }
    }

    #[test]
    fn the_json_detail_carries_the_incident_the_timeline_and_the_findings() {
        let host = Host::new();
        let config = host.run_agent(&HIGH_THEN_RECOVERED);
        let id = only_incident(&config, at(30));
        let detail = json(&config, &IncidentsArgs { id: Some(id.clone()), ..args() }, at(30));
        assert_eq!(detail["incident"]["id"], id.as_str());
        assert!(detail["incident"]["resolved_at"].is_u64());
        let changes: Vec<&str> = detail["timeline"]
            .as_array()
            .unwrap()
            .iter()
            .map(|step| step["change"].as_str().unwrap())
            .collect();
        assert_eq!(changes.first(), Some(&"opened"));
        assert_eq!(changes.last(), Some(&"resolved"));
        assert_eq!(detail["timeline_dropped"], 0);
        let phases: Vec<&str> = detail["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|finding| finding["phase"].as_str().unwrap())
            .collect();
        assert_eq!(phases.first(), Some(&"raised"));
        assert_eq!(phases.last(), Some(&"cleared"));
        assert_eq!(detail["findings_dropped"], 0);
    }

    #[test]
    fn a_finding_that_comes_back_inside_the_cooldown_is_one_member_with_its_count() {
        let host = Host::new();
        let mut config = host.agent_config();
        config.observers.incidents.cooldown = Duration::from_secs(300);
        let config = host.run_agent_with(config, &[(95, 6), (40, 8), (95, 6), (40, 8), (95, 6)]);
        let now = at(60);
        let id = only_incident(&config, now);
        let args = IncidentsArgs { id: Some(id), ..args() };
        let detail = json(&config, &args, now);
        let members = detail["incident"]["members"].as_array().unwrap();
        assert_eq!(members.len(), 1, "{detail}");
        assert_eq!(members[0]["occurrences"], 3);
        assert!(members[0]["cleared_at"].is_null());
        assert!(members[0]["last_raised_at"].as_u64() > members[0]["since"].as_u64());
        let (out, _) = run(&config, &args, now).unwrap();
        let header = out.lines().find(|line| line.contains("SEVERITY") && line.contains("TIMES"));
        assert!(header.is_some(), "{out}");
        let row = out.lines().find(|line| line.contains("memory.high_usage")).unwrap();
        assert!(row.split_whitespace().any(|word| word == "3"), "{row}");
    }

    #[test]
    fn the_json_list_is_an_array_and_an_open_incident_has_no_resolution() {
        let host = Host::new();
        let config = host.run_agent(&[(95, 6)]);
        let listed = json(&config, &args(), at(6));
        let rows = listed.as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["domain"], "memory");
        assert!(rows[0]["resolved_at"].is_null());
        let empty = json(&config, &args(), at(6));
        assert_eq!(empty, listed);
    }

    #[test]
    fn an_unknown_id_is_an_error_that_points_to_the_listing() {
        let host = Host::new();
        let config = host.run_agent(&HIGH_THEN_RECOVERED);
        let error =
            run(&config, &IncidentsArgs { id: Some("memory-1".to_owned()), ..args() }, at(30))
                .unwrap_err();
        assert!(matches!(&error, CliError::UnknownIncident(id) if id == "memory-1"));
        assert!(error.to_string().contains("sysora incidents --all"), "{error}");
    }

    #[test]
    fn a_records_file_that_does_not_exist_is_an_error_naming_it() {
        let host = Host::new();
        let config = host.run_agent(&[(95, 6)]);
        let missing = host.path().join("absent.jsonl");
        let error =
            run(&config, &IncidentsArgs { records: vec![missing.clone()], ..args() }, at(6))
                .unwrap_err();
        let message = crate::report(&error);
        assert!(message.contains(&format!("cannot read {}", missing.display())), "{message}");
    }

    #[test]
    fn explicit_records_replace_the_configured_sinks() {
        let host = Host::new();
        let config = host.run_agent(&HIGH_THEN_RECOVERED);
        let copy = host.path().join("copy.jsonl");
        fs::copy(host.records_path(), &copy).unwrap();
        let elsewhere =
            Config { sinks: vec![SinkConfig::Stdout {}], status: disabled(&config), ..config };
        let (out, err) =
            run(&elsewhere, &IncidentsArgs { all: true, records: vec![copy], ..args() }, at(30))
                .unwrap();
        assert!(out.contains("resolved"), "{out}");
        assert_eq!(err, "");
    }

    #[test]
    fn with_nothing_to_read_the_answer_says_so_instead_of_claiming_all_is_well() {
        let host = Host::new();
        let config = Config {
            sinks: vec![SinkConfig::Stdout {}],
            status: disabled(&host.agent_config()),
            ..host.agent_config()
        };
        let (out, err) = run(&config, &args(), at(0)).unwrap();
        assert_eq!(out, "No open incidents.\n");
        assert!(err.contains("nothing to read incidents from"), "{err}");
    }

    #[test]
    fn an_incident_known_only_from_the_status_file_is_listed_and_shown_without_a_timeline() {
        let host = Host::new();
        let config = host.run_agent(&[(95, 6)]);
        let status_only = Config { sinks: vec![SinkConfig::Stdout {}], ..config };
        let id = only_incident(&status_only, at(6));
        let (out, err) =
            run(&status_only, &IncidentsArgs { id: Some(id), ..args() }, at(6)).unwrap();
        assert!(out.contains("state     open since "), "{out}");
        assert!(out.contains("\nmembers\n"), "{out}");
        assert!(!out.contains("\ntimeline\n"), "{out}");
        assert!(err.contains("no records of this incident were found"), "{err}");
    }

    #[test]
    fn asking_for_resolved_incidents_without_a_records_file_explains_why_none_appear() {
        let host = Host::new();
        let config = host.run_agent(&[(95, 6)]);
        let status_only = Config { sinks: vec![SinkConfig::Stdout {}], ..config };
        let (_, err) = run(&status_only, &IncidentsArgs { all: true, ..args() }, at(6)).unwrap();
        assert!(err.contains("resolved incidents are only kept in a records file"), "{err}");
        assert!(err.contains("add a file sink"), "{err}");
    }

    #[test]
    fn open_incidents_of_an_agent_that_stopped_reporting_come_with_a_warning() {
        let host = Host::new();
        let config = host.run_agent(&[(95, 6)]);
        let later = at(5).saturating_add(Duration::from_secs(3_600));
        let (out, err) = run(&config, &args(), later).unwrap();
        assert!(out.contains("open"), "{out}");
        assert!(err.contains("the agent is not reporting"), "{err}");
        let (_, live) = run(&config, &args(), at(6)).unwrap();
        assert_eq!(live, "");
    }

    #[test]
    fn the_limit_keeps_the_newest_incidents_and_says_how_many_were_left_out() {
        let host = Host::new();
        let config = host.run_agent(&[(95, 6), (40, 20), (95, 6)]);
        let all = IncidentsArgs { all: true, ..args() };
        let both = json(&config, &all, at(40));
        let rows = both.as_array().unwrap();
        assert_eq!(rows.len(), 2);
        let newest = rows[0]["id"].as_str().unwrap().to_owned();
        assert!(rows[0]["opened_at"].as_u64() > rows[1]["opened_at"].as_u64());

        let (out, err) = run(&config, &IncidentsArgs { limit: 1, ..all }, at(40)).unwrap();
        assert!(out.contains(&newest), "{out}");
        assert_eq!(out.lines().count(), 2, "{out}");
        assert!(err.contains("1 more not shown"), "{err}");
    }

    #[test]
    fn lines_that_cannot_be_read_are_counted_in_a_note() {
        let host = Host::new();
        let config = host.run_agent(&[(95, 6)]);
        let mut file = fs::OpenOptions::new().append(true).open(host.records_path()).unwrap();
        file.write_all(b"this is not a record\n\xff\xfe\n").unwrap();
        let (out, err) = run(&config, &args(), at(6)).unwrap();
        assert!(out.contains("memory-"), "{out}");
        assert!(err.contains("2 lines of the records could not be read"), "{err}");
    }

    fn disabled(config: &Config) -> sysora_agent::StatusConfig {
        sysora_agent::StatusConfig { enabled: false, ..config.status.clone() }
    }
}
