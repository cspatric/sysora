use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use serde_json::json;
use sysora_coder::{
    Coder, CoderError, ModelHandle, Run, TestExecutor, evaluate, generate, run_model_arm,
};
use sysora_provider::Cancel;
use sysora_tool::CancelToken;

use super::args::EvalArgs;
use super::common::{environment, executor, role};
use super::fail;
use crate::{CliError, Locations, Outcome};

fn prepare_output(output: &Path) -> Result<(), CliError> {
    let used = std::fs::read_dir(output).is_ok_and(|mut entries| entries.next().is_some());
    if used {
        return Err(fail(format!(
            "{} is not empty, name a directory that does not exist yet or is empty",
            output.display()
        )));
    }
    std::fs::create_dir_all(output)
        .map_err(|error| fail(format!("cannot create {}: {}", output.display(), error.kind())))
}

pub(super) fn execute(
    args: &EvalArgs,
    _config: Option<&Path>,
    providers: Option<&Path>,
    locations: &Locations,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let seed = args.tests.seed.unwrap_or(1);
    let role = role(&args.limits, None)?;
    let executor = executor(&args.tests)?;
    let gateway = match &args.provider {
        Some(name) => Some(Arc::new(crate::providers::gateway(providers, &role.name, Some(name))?)),
        None => None,
    };
    prepare_output(&args.output)?;
    let scratch = args.output.join("scratch");
    let tasks = generate(&args.output.join("tasks")).map_err(fail)?;
    let mut evaluation = evaluate(&tasks, executor.as_ref(), &scratch, seed).map_err(fail)?;
    if let Some(gateway) = gateway {
        let shared: Arc<dyn TestExecutor> = executor;
        let mut solve = |_: &_, prepared, tests| -> Result<Run, CoderError> {
            let model = ModelHandle::connect(&gateway, &role, &Cancel::new())?;
            let environment = environment(&args.infra, &role, locations)
                .map_err(|error| CoderError::Session(error.to_string()))?;
            Coder::new(role.clone(), environment, model)?.run(prepared, tests, &CancelToken::new())
        };
        run_model_arm(&tasks, &mut evaluation, &shared, &scratch, &mut solve).map_err(fail)?;
    }
    let card = evaluation.scorecard();
    let result = json!({"seed": seed, "scorecard": card, "tasks": evaluation.tasks});
    let file = args.output.join("result.json");
    let bytes = serde_json::to_vec_pretty(&result)?;
    std::fs::write(&file, bytes)
        .map_err(|error| fail(format!("cannot write {}: {}", file.display(), error.kind())))?;
    if args.json {
        serde_json::to_writer_pretty(&mut *out, &result)?;
        writeln!(out)?;
    } else {
        write!(out, "{}", card.render(&evaluation))?;
        writeln!(out, "\nresults written to {}", file.display())?;
    }
    Ok(Outcome::from_success(card.valid_tasks > 0))
}
