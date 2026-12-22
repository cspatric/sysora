use std::io::Write;

use sysora_audit::{
    Actor, AuditConfig, Filter, Key, Outcome as Verdict, VerifyOptions, Writer, read_entries,
    verify as verify_chain,
};

use super::args::{DirArgs, ShowArgs, VerifyArgs};
use super::{fail, now, operator_id};
use crate::{CliError, Locations, Outcome};

const MAX_KEY_FILE_BYTES: u64 = 512;

fn directory(args: &DirArgs, locations: &Locations) -> std::path::PathBuf {
    args.dir.clone().unwrap_or_else(|| locations.audit_dir())
}

pub fn init(
    args: &DirArgs,
    locations: &Locations,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let dir = directory(args, locations);
    let (writer, key) =
        Writer::initialize(&dir, &AuditConfig::default(), now(), &Actor::operator(&operator_id()))
            .map_err(fail)?;
    writeln!(out, "audit chain {} created in {}", writer.chain(), dir.display())?;
    writeln!(out, "root key, shown once: {}", *key.to_hex())?;
    writeln!(
        out,
        "keep the key off this host: `sysora audit verify` needs it, and the host cannot read it back"
    )?;
    Ok(Outcome::Success)
}

fn read_key(path: &std::path::Path) -> Result<Key, CliError> {
    use std::io::Read;
    let file = std::fs::File::open(path)
        .map_err(|error| fail(format!("cannot read the key file: {}", error.kind())))?;
    let mut text = String::new();
    file.take(MAX_KEY_FILE_BYTES)
        .read_to_string(&mut text)
        .map_err(|error| fail(format!("cannot read the key file: {}", error.kind())))?;
    Key::from_hex(text.trim()).map_err(|_| fail("the key file does not hold a key in hex"))
}

pub fn verify(
    args: &VerifyArgs,
    locations: &Locations,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let dir = directory(&args.dir, locations);
    let key = read_key(&args.key_file)?;
    let report = verify_chain(&dir, &key, &VerifyOptions::default()).map_err(fail)?;
    if args.json {
        writeln!(out, "{}", serde_json::to_string_pretty(&report)?)?;
    } else {
        writeln!(out, "chain {}", report.chain.as_deref().unwrap_or("none"))?;
        writeln!(out, "segments {}, entries {}", report.segments, report.entries)?;
        for warning in &report.warnings {
            writeln!(out, "warning: {warning:?}")?;
        }
        match &report.outcome {
            Verdict::Verified => writeln!(out, "verified")?,
            Verdict::Broken { first_break } => writeln!(out, "BROKEN: {first_break}")?,
        }
    }
    Ok(Outcome::from_success(report.outcome == Verdict::Verified))
}

pub fn show(
    args: &ShowArgs,
    locations: &Locations,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let dir = directory(&args.dir, locations);
    let filter = Filter {
        session: args.session.clone(),
        kind: args.kind.clone(),
        from_seq: None,
        last: args.last.clamp(1, sysora_audit::MAX_SHOWN),
    };
    let shown = read_entries(&dir, &filter).map_err(fail)?;
    for entry in &shown.entries {
        if args.json {
            writeln!(out, "{}", serde_json::to_string(entry)?)?;
        } else {
            writeln!(
                out,
                "{:>6}  {}  {}  {}",
                entry.seq,
                entry.at.as_unix_millis(),
                entry.actor.id,
                entry.kind()
            )?;
        }
    }
    if !args.json {
        writeln!(
            out,
            "{} of {} matching entries, {} unreadable, chain checked in order: {}",
            shown.entries.len(),
            shown.matched,
            shown.unreadable,
            shown.verified
        )?;
    }
    Ok(Outcome::Success)
}
