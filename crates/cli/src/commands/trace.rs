use std::collections::HashSet;
use std::io::{self, Write};

use serde::Serialize;
use sysora_agent::{TraceHeader, TraceReader};
use sysora_telemetry::Timestamp;

use crate::args::{Format, TraceArgs};
use crate::render;
use crate::{CliError, Outcome};

#[derive(Serialize)]
struct Summary<'a> {
    header: &'a TraceHeader,
    rounds: u64,
    values: u64,
    series: usize,
    interruptions: u64,
    first_at: Option<Timestamp>,
    last_at: Option<Timestamp>,
    truncated: bool,
}

pub(crate) fn execute(args: &TraceArgs, out: &mut dyn Write) -> Result<Outcome, CliError> {
    let mut reader = TraceReader::open(&args.trace)?;
    let mut rounds = 0_u64;
    let mut values = 0_u64;
    let mut interruptions = 0_u64;
    let mut series = HashSet::new();
    let mut first_at = None;
    let mut last_at = None;
    while let Some(observation) = reader.next_observation()? {
        rounds += 1;
        values += u64::try_from(observation.samples.len()).unwrap_or(u64::MAX);
        interruptions += u64::try_from(observation.discontinuities.len()).unwrap_or(u64::MAX);
        series.extend(observation.samples.iter().map(sysora_telemetry::Sample::key));
        first_at.get_or_insert(observation.at);
        last_at = Some(observation.at);
    }
    let summary = Summary {
        header: reader.header(),
        rounds,
        values,
        series: series.len(),
        interruptions,
        first_at,
        last_at,
        truncated: reader.truncated(),
    };
    match args.format {
        Format::Json => {
            serde_json::to_writer_pretty(&mut *out, &summary)?;
            writeln!(out)?;
        }
        Format::Text => write_text(out, &args.trace.display().to_string(), &summary)?,
    }
    Ok(Outcome::Success)
}

fn write_text(out: &mut dyn Write, path: &str, summary: &Summary<'_>) -> io::Result<()> {
    let header = summary.header;
    writeln!(out, "trace          {path}")?;
    writeln!(out, "schema         {}", header.schema)?;
    writeln!(out, "written by     sysora {}", header.version)?;
    writeln!(out, "run            {}, started {}", header.boot_id, render::utc(header.started_at))?;
    writeln!(out, "interval       {}", render::duration(header.interval()))?;
    match (summary.first_at, summary.last_at) {
        (Some(first), Some(last)) => writeln!(
            out,
            "rounds         {} from {} to {}",
            summary.rounds,
            render::utc(first),
            render::utc(last)
        )?,
        _ => writeln!(out, "rounds         0")?,
    }
    writeln!(out, "series         {}", summary.series)?;
    writeln!(out, "values         {}", summary.values)?;
    writeln!(out, "interruptions  {}", summary.interruptions)?;
    for (key, value) in &header.resource {
        writeln!(out, "resource       {key} = {value}")?;
    }
    if summary.truncated {
        writeln!(out, "the trace ends in a torn line")?;
    }
    Ok(())
}
