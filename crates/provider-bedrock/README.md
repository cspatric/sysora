# sysora-provider-bedrock

Adapter for Amazon Bedrock through the Converse API, behind the neutral `Provider` trait of
`sysora-provider`. The request signing (AWS Signature Version 4) is implemented in this crate on
top of the `hmac` and `sha2` crates, so no cloud SDK and no async runtime are linked.

## What it does

- Sends `POST /model/{model}/converse` with the system prompt, the messages, `inferenceConfig`
  (`maxTokens`, `temperature`, `stopSequences`) and `toolConfig` when tools are declared.
- Decodes text and tool-use blocks, the stop reason and the token usage. Blocks of other kinds
  (reasoning, images) are ignored.
- Resolves the credentials every time a request is made, so a rotated key or session token is used
  by the next call. The adapter holds references only: `access_key_id`, `secret_access_key` and an
  optional `session_token`. The AWS credential chain (profiles, instance metadata, SSO) is not
  implemented: the references must point at the values.
- Signs `content-type`, `host`, `x-amz-date` and, when present, `x-amz-security-token`. The
  `Host` header is set explicitly so that the signed value is the sent value. The model id is one
  encoded path segment, and the canonical path is encoded a second time as the scheme requires for
  services other than S3.
- Redacts the access key id, the secret access key, the session token and the signature from any
  error text that echoes them.

## What it does not do

- No streaming: `ConverseStream` answers with a binary event stream that is not implemented, so
  `can_stream` is false and a stream request is an `Unsupported` error.
- No JSON mode, and `ToolChoice::None` while tools are declared is refused, because the Converse
  API has no such choice. An empty tool result is sent as the text `(no output)`, because the API
  refuses empty text.
- No discovery: the runtime endpoint has no model metadata call, so capabilities come from the
  configuration only and are reported as unknown otherwise.
- Health is an empty conversation, which the service refuses with a validation error. A `400` is
  read as "the endpoint was reached and answered", a `404` as "the model is not available", a `403`
  as a credential error. No tokens are spent. Whether a `400` also proves the permission to invoke
  the model depends on the order of checks inside the service: **Verify** against a real account.
- Real-service behavior is **Verify**: the tests use hand-written transcripts and a local mock, and
  the live suite stays skipped unless `SYSORA_LIVE_BEDROCK_ENDPOINT`, `SYSORA_LIVE_BEDROCK_MODEL`,
  `SYSORA_LIVE_BEDROCK_KEY_VARIABLE`, `SYSORA_LIVE_BEDROCK_SECRET_VARIABLE` and
  `SYSORA_LIVE_BEDROCK_REGION` are set.

## Example

```
use sysora_provider_bedrock::{BedrockConfig, BedrockProvider};
use sysora_secret::{Resolver, SecretRef};

let key_id = SecretRef::parse("env:AWS_ACCESS_KEY_ID").unwrap();
let secret = SecretRef::parse("env:AWS_SECRET_ACCESS_KEY").unwrap();
let config = BedrockConfig::new("us-east-1", key_id, secret);
assert_eq!(config.endpoint(), "https://bedrock-runtime.us-east-1.amazonaws.com");
let provider = BedrockProvider::new(config, Resolver::from_process());
assert!(provider.is_ok());
```

## Signing

`sigv4::sign` takes the method, the path as sent, an already canonical query string, the signed
headers, the payload, the region, the service, the key and an explicit time in seconds. The
tests reproduce the example of the AWS documentation for `ListUsers` step by step (canonical
request hash, signing key, signature) and the `get-vanilla` case of the AWS signing test suite.
