use sysora_intelligence::{Kind, ProviderEntry, valid_name};
use sysora_prompt::{Choice, Confirm, Hidden, Input, Prompter, Select, Terminal};
use sysora_secret::{Secret, SecretStore};

use super::store::failure;
use crate::CliError;

pub(crate) struct Answer {
    pub name: String,
    pub entry: ProviderEntry,
}

struct Keys<'a> {
    store: Option<&'a SecretStore>,
}

fn text<T: Terminal>(
    prompter: &mut Prompter<T>,
    title: &str,
    initial: &str,
    check: &dyn Fn(&str) -> Result<(), String>,
) -> Result<String, CliError> {
    let value = prompter.input(Input::new(title).initial(initial).validate(check))?;
    Ok(value.trim().to_owned())
}

fn not_empty(value: &str) -> Result<(), String> {
    if value.trim().is_empty() { Err("this cannot be empty".to_owned()) } else { Ok(()) }
}

fn number(value: &str) -> Result<(), String> {
    value.trim().parse::<u32>().map(|_| ()).map_err(|_| "a whole number of tokens".to_owned())
}

fn absolute(value: &str) -> Result<(), String> {
    if value.trim().starts_with('/') { Ok(()) } else { Err("an absolute path".to_owned()) }
}

fn reference<T: Terminal>(
    prompter: &mut Prompter<T>,
    keys: &Keys<'_>,
    what: &str,
    stored_as: &str,
    optional: bool,
) -> Result<Option<String>, CliError> {
    let mut choices = vec![
        Choice::new("Read it from an environment variable").hint("env:NAME"),
        Choice::new("Read it from a file").hint("file:/path"),
    ];
    if keys.store.is_some() {
        choices.push(Choice::new("Type it now").hint("stored in a private file, never shown"));
    }
    if optional {
        choices.push(Choice::new("No credential"));
    }
    let title = format!("Where does the {what} come from?");
    let picked = prompter.select(Select::new(&title, &choices))?;
    let label = choices[picked].label.as_str();
    if label.starts_with("Read it from an environment") {
        let name = text(prompter, "Name of the environment variable", "", &not_empty)?;
        return Ok(Some(format!("env:{name}")));
    }
    if label.starts_with("Read it from a file") {
        let path = text(prompter, "Absolute path of the file", "", &absolute)?;
        return Ok(Some(format!("file:{path}")));
    }
    if label.starts_with("Type it now") {
        let secret: Secret = {
            let typed =
                prompter.hidden(Hidden::new(&format!("The {what}")).validate(&not_empty))?;
            Secret::from_text(&typed)
        };
        let store = keys.store.ok_or_else(|| failure("no place to store the credential"))?;
        let reference = store.put(stored_as, &secret).map_err(failure)?;
        return Ok(Some(reference.to_string()));
    }
    Ok(None)
}

pub(crate) fn provider<T: Terminal>(
    prompter: &mut Prompter<T>,
    store: Option<&SecretStore>,
    given: Option<&str>,
) -> Result<Answer, CliError> {
    let keys = Keys { store };
    let kinds = [
        Choice::new("OpenAI-compatible").hint("OpenAI, vLLM, LM Studio, a llama.cpp server"),
        Choice::new("Ollama").hint("a local or remote Ollama server"),
        Choice::new("Anthropic").hint("the Messages API"),
        Choice::new("Amazon Bedrock").hint("the Converse API"),
        Choice::new("Local GGUF model").hint("run by a supervised llama-server"),
    ];
    let kind = Kind::ALL[prompter.select(Select::new("Which kind of provider?", &kinds))?];
    let name = match given {
        Some(name) => name.to_owned(),
        None => text(prompter, "A name for this provider", kind.as_str(), &|value: &str| {
            if valid_name(value) {
                Ok(())
            } else {
                Err("lowercase letters, digits, dashes and underscores".to_owned())
            }
        })?,
    };
    let classes = [
        Choice::new("local").hint("this host: the model never leaves it"),
        Choice::new("private").hint("your own network or cloud account"),
        Choice::new("external").hint("a third party: only aggregates may be sent"),
    ];
    let class = ["local", "private", "external"]
        [prompter.select(Select::new("Where does the data go?", &classes))?];
    let model_title =
        if kind == Kind::Gguf { "A name for the model (sent as its alias)" } else { "Model name" };
    let model = text(prompter, model_title, "", &not_empty)?;
    let mut entry = ProviderEntry::new(kind, class, model);
    match kind {
        Kind::Openai | Kind::Ollama => {
            let initial = if kind == Kind::Ollama { "http://127.0.0.1:11434" } else { "" };
            entry.endpoint = Some(text(prompter, "Endpoint URL", initial, &not_empty)?);
            entry.api_key =
                reference(prompter, &keys, "API key", &format!("{name}-api-key"), true)?;
        }
        Kind::Anthropic => {
            entry.api_key =
                reference(prompter, &keys, "API key", &format!("{name}-api-key"), false)?;
        }
        Kind::Bedrock => {
            entry.region = Some(text(prompter, "AWS region", "us-east-1", &not_empty)?);
            entry.access_key_id = reference(
                prompter,
                &keys,
                "access key id",
                &format!("{name}-access-key-id"),
                false,
            )?;
            entry.secret_access_key = reference(
                prompter,
                &keys,
                "secret access key",
                &format!("{name}-secret-access-key"),
                false,
            )?;
        }
        Kind::Gguf => {
            entry.binary =
                Some(text(prompter, "Absolute path of llama-server", "", &absolute)?.into());
            entry.model_file =
                Some(text(prompter, "Absolute path of the .gguf file", "", &absolute)?.into());
        }
    }
    let needs = matches!(kind, Kind::Openai | Kind::Anthropic | Kind::Bedrock);
    if needs || prompter.confirm(Confirm::new("Declare the context window?").initial(false))? {
        let window = text(prompter, "Context window in tokens", "", &number)?;
        entry.capabilities.context_window = window.parse().ok();
    }
    Ok(Answer { name, entry })
}
