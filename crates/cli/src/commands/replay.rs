use std::io::{self, Write};

use sysora_agent::{Config, MemorySink, Record, ReplayReport, TraceReader, replay};

use crate::args::{Format, TraceArgs};
use crate::render::{self, Table};
use crate::{CliError, Outcome};

pub(crate) fn execute(
    config: &Config,
    args: &TraceArgs,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let reader = TraceReader::open(&args.trace)?;
    let sink = MemorySink::new();
    let report = replay(config.clone(), reader, sink.clone())?;
    let records = sink.take();
    match args.format {
        Format::Json => {
            for record in &records {
                serde_json::to_writer(&mut *out, record)?;
                writeln!(out)?;
            }
            write_summary(err, &report)?;
        }
        Format::Text => {
            write_records(out, &records)?;
            write_summary(out, &report)?;
        }
    }
    Ok(Outcome::Success)
}

fn write_records(out: &mut dyn Write, records: &[Record]) -> io::Result<()> {
    if records.is_empty() {
        return writeln!(out, "no records\n");
    }
    let mut table =
        Table::new(&["TIME", "RECORD", "PHASE", "SEVERITY", "DOMAIN", "WHAT", "SUMMARY"]);
    for record in records {
        table.row(match record {
            Record::Finding { finding, .. } | Record::Shadow { finding, .. } => vec![
                render::utc(finding.at),
                if matches!(record, Record::Shadow { .. }) { "shadow" } else { "finding" }
                    .to_owned(),
                finding.phase.as_str().to_owned(),
                finding.severity.to_string(),
                finding.domain.to_string(),
                finding.rule.clone(),
                finding.summary.clone(),
            ],
            Record::Incident { event, .. } => vec![
                render::utc(event.incident.updated_at),
                "incident".to_owned(),
                event.change.as_str().to_owned(),
                event.incident.severity.to_string(),
                event.incident.domain.to_string(),
                event.incident.id.clone(),
                format!("{} active findings", event.incident.active_count()),
            ],
        });
    }
    table.write(out, 0)?;
    writeln!(out)
}

fn write_summary(out: &mut dyn Write, report: &ReplayReport) -> io::Result<()> {
    let span = match (report.first_at, report.last_at) {
        (Some(first), Some(last)) => {
            format!(" from {} to {}", render::utc(first), render::utc(last))
        }
        _ => String::new(),
    };
    writeln!(out, "replayed {} rounds{span}", report.rounds)?;
    writeln!(
        out,
        "{} findings, {} incident events, {} series interruptions",
        report.findings, report.incident_events, report.interruptions
    )?;
    if report.truncated {
        writeln!(out, "the trace ends in a torn line, the rounds before it were replayed")?;
    }
    Ok(())
}
