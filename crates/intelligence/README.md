# sysora-intelligence

The providers file of the intelligence plane. It turns `providers.toml` into a running
`sysora_provider::Gateway`:

- a strict schema (`[providers.<name>]` and `[agents.<role>]`): unknown keys and sections are
  rejected, every provider states its data class, and options that do not apply to a kind are
  refused;
- credentials are references only (`env:NAME`, `file:/path`, `credential:NAME`): a literal value in
  a key field is refused and the error names the key, never the value, and type errors never echo
  what was written;
- editing operations that keep the file valid (`add_provider`, `remove_provider`, `set_agent`);
- a factory that builds one adapter per provider and the gateway with the roles, the budgets and the
  fallback chains, without any network access or secret resolution;
- a test runner that probes one provider and optionally sends a tiny request.

```
use sysora_intelligence::ProvidersFile;

let text = r#"
[providers.cloud]
kind = "anthropic"
class = "external"
model = "claude-model"
api_key = "env:ANTHROPIC_API_KEY"

[providers.cloud.capabilities]
context_window = 200000

[agents.analyst]
provider = "cloud"
"#;
let file = ProvidersFile::parse(text).unwrap();
assert_eq!(file.providers.len(), 1);

let literal = text.replace("env:ANTHROPIC_API_KEY", "sk-not-a-reference-0123456789");
let error = ProvidersFile::parse(&literal).unwrap_err();
assert!(error.to_string().contains("providers.cloud.api_key"));
assert!(!error.to_string().contains("0123456789"));
```
