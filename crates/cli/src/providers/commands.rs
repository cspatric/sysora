use std::io::Write;
use std::path::PathBuf;

use serde_json::json;
use sysora_intelligence::{
    AgentEntry, Kind, ProviderEntry, ProvidersFile, TestReport, digest_of, run_test,
};
use sysora_provider::Cancel;
use sysora_secret::{Resolver, harden_process};
use sysora_telemetry::Timestamp;

use super::args::{
    AgentSetArgs, JsonArgs, ProviderAddArgs, ProviderNameArgs, ProviderRemoveArgs, ProviderTestArgs,
};
use super::store::{failure, find, load, render, save, target};
use crate::{CliError, Locations, Outcome};

pub(crate) struct Env {
    pub flag: Option<PathBuf>,
    pub locations: Locations,
    pub now: Timestamp,
}

impl Env {
    fn load(&self) -> Result<ProvidersFile, CliError> {
        load(find(self.flag.as_deref(), &self.locations).as_deref(), false)
    }

    fn path(&self) -> PathBuf {
        target(self.flag.as_deref(), &self.locations)
    }
}

fn print_json(out: &mut dyn Write, value: &serde_json::Value) -> Result<(), CliError> {
    serde_json::to_writer_pretty(&mut *out, value)?;
    writeln!(out)?;
    Ok(())
}

fn commit(
    env: &Env,
    file: &ProvidersFile,
    dry_run: bool,
    done: &str,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    if dry_run {
        out.write_all(render(file)?.as_bytes())?;
        return Ok(Outcome::Success);
    }
    let path = env.path();
    let backup = save(&path, file, env.now)?;
    writeln!(out, "{done} ({})", path.display())?;
    if let Some(backup) = backup {
        writeln!(out, "Kept the previous file as {}", backup.display())?;
    }
    Ok(Outcome::Success)
}

pub(crate) fn entry_from_flags(args: &ProviderAddArgs) -> Result<ProviderEntry, CliError> {
    let kind = args
        .kind
        .as_deref()
        .and_then(Kind::parse)
        .ok_or_else(|| failure("--kind is required without a terminal"))?;
    let class = args
        .class
        .clone()
        .ok_or_else(|| failure("--class is required: local, private or external"))?;
    let model = args.model.clone().ok_or_else(|| failure("--model is required"))?;
    let mut entry = ProviderEntry::new(kind, class, model);
    entry.endpoint.clone_from(&args.endpoint);
    entry.api_key.clone_from(&args.api_key);
    entry.region.clone_from(&args.region);
    entry.access_key_id.clone_from(&args.access_key_id);
    entry.secret_access_key.clone_from(&args.secret_access_key);
    entry.session_token.clone_from(&args.session_token);
    entry.binary.clone_from(&args.binary);
    entry.model_file.clone_from(&args.model_file);
    entry.model_sha256.clone_from(&args.model_sha256);
    entry.max_sensitivity.clone_from(&args.max_sensitivity);
    entry.timeout_seconds = args.timeout_seconds;
    entry.capabilities.context_window = args.context_window;
    Ok(entry)
}

pub(crate) fn pin_model(entry: &mut ProviderEntry) -> Result<(), CliError> {
    if entry.kind != Kind::Gguf || entry.model_sha256.is_some() {
        return Ok(());
    }
    let Some(path) = &entry.model_file else { return Ok(()) };
    let file = std::fs::File::open(path)
        .map_err(|_| failure("the model file cannot be read to compute its SHA-256"))?;
    entry.model_sha256 =
        Some(digest_of(file).map_err(|_| failure("the model file could not be read completely"))?);
    Ok(())
}

pub(crate) fn add_entry(
    env: &Env,
    name: &str,
    mut entry: ProviderEntry,
    replace: bool,
    dry_run: bool,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    pin_model(&mut entry)?;
    let mut file = env.load()?;
    file.add_provider(name, entry, replace).map_err(failure)?;
    file.build(&Resolver::from_process(), Some(name)).map_err(failure)?;
    commit(env, &file, dry_run, &format!("Added provider {name}"), out)
}

pub(crate) fn add(
    env: &Env,
    args: &ProviderAddArgs,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let entry = entry_from_flags(args)?;
    add_entry(env, &args.name, entry, args.replace, args.dry_run, out)
}

pub(crate) fn list(env: &Env, args: &JsonArgs, out: &mut dyn Write) -> Result<Outcome, CliError> {
    let file = env.load()?;
    if args.json {
        print_json(out, &serde_json::to_value(&file.providers)?)?;
        return Ok(Outcome::Success);
    }
    if file.providers.is_empty() {
        writeln!(out, "No provider is configured: `sysora config provider add` adds one.")?;
        return Ok(Outcome::Success);
    }
    let width = file.providers.keys().map(String::len).max().unwrap_or(4).max(4);
    writeln!(out, "{:<width$}  {:<9}  {:<8}  MODEL", "NAME", "KIND", "CLASS")?;
    for (name, entry) in &file.providers {
        writeln!(
            out,
            "{name:<width$}  {:<9}  {:<8}  {}",
            entry.kind.as_str(),
            entry.class,
            entry.model
        )?;
    }
    Ok(Outcome::Success)
}

pub(crate) fn show(
    env: &Env,
    args: &ProviderNameArgs,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let file = env.load()?;
    let entry = file
        .providers
        .get(&args.name)
        .ok_or_else(|| failure(format!("no provider is named {}", args.name)))?;
    let users: Vec<&String> = file
        .agents
        .iter()
        .filter(|(_, agent)| agent.provider == args.name || agent.fallbacks.contains(&args.name))
        .map(|(role, _)| role)
        .collect();
    if args.json {
        print_json(out, &json!({"name": args.name, "provider": entry, "roles": users}))?;
        return Ok(Outcome::Success);
    }
    let single = ProvidersFile {
        providers: std::iter::once((args.name.clone(), entry.clone())).collect(),
        agents: std::collections::BTreeMap::new(),
    };
    out.write_all(render(&single)?.as_bytes())?;
    let roles: Vec<&str> = users.iter().map(|role| role.as_str()).collect();
    writeln!(
        out,
        "# used by: {}",
        if roles.is_empty() { "no role".to_owned() } else { roles.join(", ") }
    )?;
    Ok(Outcome::Success)
}

pub(crate) fn remove(
    env: &Env,
    args: &ProviderRemoveArgs,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let mut file = env.load()?;
    file.remove_provider(&args.name).map_err(failure)?;
    commit(env, &file, args.dry_run, &format!("Removed provider {}", args.name), out)
}

pub(crate) fn agent_set(
    env: &Env,
    args: &AgentSetArgs,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let mut file = env.load()?;
    let entry = AgentEntry {
        provider: args.provider.clone(),
        model: args.model.clone(),
        max_input_tokens: args.max_input_tokens,
        max_output_tokens: args.max_output_tokens,
        session_tokens: args.session_tokens,
        fallbacks: args.fallbacks.clone(),
    };
    file.set_agent(&args.role, entry).map_err(failure)?;
    file.build(&Resolver::from_process(), None).map_err(failure)?;
    commit(env, &file, args.dry_run, &format!("Set agent role {}", args.role), out)
}

pub(crate) fn agent_show(
    env: &Env,
    args: &JsonArgs,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let file = env.load()?;
    if args.json {
        print_json(out, &serde_json::to_value(&file.agents)?)?;
        return Ok(Outcome::Success);
    }
    if file.agents.is_empty() {
        writeln!(out, "No agent role is configured: `sysora config agent set` binds one.")?;
    }
    for (role, agent) in &file.agents {
        let chain: Vec<&str> = std::iter::once(agent.provider.as_str())
            .chain(agent.fallbacks.iter().map(String::as_str))
            .collect();
        writeln!(out, "{role}: {}", chain.join(" -> "))?;
        for (label, value) in [
            ("max input tokens", agent.max_input_tokens.map(u64::from)),
            ("max output tokens", agent.max_output_tokens.map(u64::from)),
            ("session tokens", agent.session_tokens),
        ] {
            if let Some(value) = value {
                writeln!(out, "  {label}: {value}")?;
            }
        }
    }
    Ok(Outcome::Success)
}

fn describe(report: &TestReport, out: &mut dyn Write) -> Result<(), CliError> {
    writeln!(out, "{} ({}, class {})", report.provider, report.kind, report.class)?;
    writeln!(out, "  model         {}", report.model)?;
    let latency = report.health.latency_millis.map_or(String::new(), |ms| format!(" in {ms} ms"));
    let available = match report.model_available {
        Some(true) => ", model available",
        Some(false) => ", model NOT available",
        None => ", model availability unknown",
    };
    writeln!(
        out,
        "  health        {}{latency}{available}",
        if report.health.ok { "ok" } else { "failed" }
    )?;
    if !report.health.ok {
        writeln!(out, "                {}", report.health.detail)?;
    }
    let context = report.capabilities.context_window;
    match context.value() {
        Some(value) => writeln!(out, "  context       {value} tokens ({})", context.source())?,
        None => writeln!(out, "  context       unknown")?,
    }
    if let Some(problem) = &report.discovery {
        writeln!(out, "  discovery     {problem}")?;
    }
    let gate: Vec<String> = report
        .gate
        .iter()
        .map(|line| format!("{} {}", line.label, if line.allowed { "allowed" } else { "blocked" }))
        .collect();
    writeln!(out, "  gate          {} (ceiling {})", gate.join(", "), report.ceiling)?;
    if let Some(request) = &report.request {
        let latency = request.latency_millis.map_or(String::new(), |ms| format!(" in {ms} ms"));
        let state = if request.ok { "ok" } else { "failed" };
        writeln!(out, "  request       {state}{latency}: {}", request.detail)?;
    }
    Ok(())
}

pub(crate) fn test(
    env: &Env,
    args: &ProviderTestArgs,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let file = env.load()?;
    let names: Vec<String> = match &args.name {
        Some(name) => vec![name.clone()],
        None => file.providers.keys().cloned().collect(),
    };
    if names.is_empty() {
        writeln!(out, "No provider is configured: `sysora config provider add` adds one.")?;
        return Ok(Outcome::Success);
    }
    let _ = harden_process();
    let resolver = Resolver::from_process();
    let cancel = Cancel::new();
    let mut reports = Vec::new();
    for name in &names {
        let report =
            run_test(&file, name, &resolver, &cancel, !args.no_request).map_err(failure)?;
        reports.push(report);
    }
    if args.json {
        print_json(out, &serde_json::to_value(&reports)?)?;
    } else {
        for report in &reports {
            describe(report, out)?;
        }
    }
    Ok(Outcome::from_success(reports.iter().all(TestReport::passed)))
}

pub(crate) fn check(env: &Env, out: &mut dyn Write) -> Result<(), CliError> {
    let Some(path) = find(env.flag.as_deref(), &env.locations) else { return Ok(()) };
    let file = load(Some(&path), true)?;
    file.build(&Resolver::from_process(), None).map_err(failure)?;
    writeln!(
        out,
        "providers file is valid ({}, {} providers, {} roles)",
        path.display(),
        file.providers.len(),
        file.agents.len()
    )?;
    Ok(())
}
