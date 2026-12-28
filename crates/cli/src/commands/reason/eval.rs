use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;

use sysora_reasoner::Role;
use sysora_reasoner::eval::{
    AnswerKey, Evaluator, LabRun, MAX_RUNS, ModelArm, Scorecard, run_directories,
};

use super::args::EvalArgs;
use super::fail;
use crate::args::Format;
use crate::{CliError, Outcome};

const MAX_KEY_BYTES: u64 = 256 * 1024;

fn key(args: &EvalArgs) -> Result<AnswerKey, CliError> {
    let Some(path) = &args.key else {
        return AnswerKey::builtin().map_err(fail);
    };
    let mut text = String::new();
    File::open(path)
        .and_then(|file| file.take(MAX_KEY_BYTES + 1).read_to_string(&mut text))
        .map_err(|error| fail(format!("cannot read {}: {}", path.display(), error.kind())))?;
    if u64::try_from(text.len()).map_or(true, |length| length > MAX_KEY_BYTES) {
        return Err(fail(format!("{} is larger than {MAX_KEY_BYTES} bytes", path.display())));
    }
    AnswerKey::parse(&text).map_err(fail)
}

fn directories(args: &EvalArgs) -> Result<Vec<std::path::PathBuf>, CliError> {
    let mut all = Vec::new();
    for path in &args.runs {
        all.extend(run_directories(path).map_err(fail)?);
        if all.len() > MAX_RUNS {
            return Err(fail(format!("more than {MAX_RUNS} runs were given")));
        }
    }
    if all.is_empty() {
        return Err(fail("no Lab run (a directory with trace.jsonl) was found"));
    }
    Ok(all)
}

fn model(args: &EvalArgs, providers: Option<&Path>) -> Result<Option<ModelArm>, CliError> {
    let Some(name) = args.provider.as_deref() else {
        return Ok(None);
    };
    let role = Role::reasoner();
    let gateway = crate::providers::gateway(providers, &role.name, Some(name))
        .map_err(|error| fail(format!("the provider `{name}` cannot be used: {error}")))?;
    Ok(Some(ModelArm { gateway: Arc::new(gateway), role }))
}

fn score(args: &EvalArgs, providers: Option<&Path>) -> Result<Scorecard, CliError> {
    let key = key(args)?;
    let directories = directories(args)?;
    let arm = model(args, providers)?;
    let mut evaluator = Evaluator::new(&key, arm.as_ref()).map_err(fail)?;
    for directory in &directories {
        let run = LabRun::load(directory).map_err(fail)?;
        evaluator.add(&run).map_err(fail)?;
    }
    Ok(evaluator.finish())
}

pub(super) fn execute(
    args: &EvalArgs,
    providers: Option<&Path>,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let card = score(args, providers)?;
    match args.format {
        Format::Json => writeln!(out, "{}", card.to_json())?,
        Format::Text => write!(out, "{}", card.to_text())?,
    }
    Ok(Outcome::Success)
}
