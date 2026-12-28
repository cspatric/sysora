use super::{
    ALNUM, BASE64, BASE64_URL, DIGITS, HEX_LOWER, PASSWORD, Rng, UPPER_BASE32, kebab, snake,
};

#[derive(Clone, Debug)]
pub struct Sample {
    pub kind: &'static str,
    pub text: String,
    pub secrets: Vec<String>,
}

pub const KINDS: &[&str] = &[
    "aws_access_key",
    "aws_secret_keyed",
    "aws_secret_bare",
    "github_token",
    "slack_token",
    "stripe_key",
    "google_api_key",
    "jwt",
    "private_key",
    "basic_auth",
    "bearer",
    "url_password",
    "keyed_env",
    "keyed_json",
    "keyed_yaml",
    "keyed_query",
    "keyed_flag",
    "keyed_connection_string",
    "keyed_header",
    "bare_base64_28_40",
    "bare_base64_41_64",
    "bare_base64url_32_64",
];

pub const GAPS: &[&str] = &["bare_hex_32", "bare_hex_64", "bare_password"];

fn lead(rng: &mut Rng) -> String {
    let hour = rng.range(0, 23);
    let minute = rng.range(0, 59);
    let second = rng.range(0, 59);
    let level = *rng.pick(&["INFO", "WARN", "ERROR", "DEBUG"]);
    let component = snake(rng, 2);
    format!("2026-12-18T{hour:02}:{minute:02}:{second:02}Z {level} [{component}]")
}

fn sentence_around(rng: &mut Rng, secret: &str) -> String {
    let head = lead(rng);
    match rng.below(6) {
        0 => format!("{head} received {secret} from upstream after {} ms", rng.number(1, 900)),
        1 => format!("{head} value {secret}"),
        2 => format!("{head} the payload was {secret}, retrying in {}s", rng.number(1, 30)),
        3 => format!("{head} {secret}"),
        4 => format!("{head} id={}; blob: {secret}; done", rng.number(1, 99999)),
        _ => format!("{head} unexpected response ({secret}) for request {}", rng.uuid()),
    }
}

fn one(kind: &'static str, text: String, secret: &str) -> Sample {
    Sample { kind, text, secrets: vec![secret.to_owned()] }
}

fn aws_access_key(rng: &mut Rng) -> Sample {
    let prefix = *rng.pick(&["AKIA", "ASIA", "AROA", "AIDA"]);
    let key = format!("{prefix}{}", rng.text(UPPER_BASE32, 16));
    let text = match rng.below(4) {
        0 => format!("{} using access key {key} for the request", lead(rng)),
        1 => format!("export AWS_ACCESS_KEY_ID={key}"),
        2 => format!("{{\"AccessKeyId\": \"{key}\", \"Expiration\": \"2026-12-18T12:00:00Z\"}}"),
        _ => format!("{} credentials loaded: {key}", lead(rng)),
    };
    one("aws_access_key", text, &key)
}

fn aws_secret_keyed(rng: &mut Rng) -> Sample {
    let secret = rng.text(BASE64, 40);
    let text = match rng.below(4) {
        0 => format!("aws_secret_access_key = {secret}"),
        1 => format!("export AWS_SECRET_ACCESS_KEY={secret}"),
        2 => format!("{{\"SecretAccessKey\": \"{secret}\"}}"),
        _ => format!("{} loaded AWS_SECRET_ACCESS_KEY: {secret}", lead(rng)),
    };
    one("aws_secret_keyed", text, &secret)
}

fn aws_secret_bare(rng: &mut Rng) -> Sample {
    let secret = rng.text(BASE64, 40);
    one("aws_secret_bare", sentence_around(rng, &secret), &secret)
}

fn github_token(rng: &mut Rng) -> Sample {
    let token = format!("ghp_{}", rng.text(ALNUM, 36));
    let text = match rng.below(4) {
        0 => format!(
            "{} git clone failed for https://x-access-token:{token}@github.com/org/repo.git",
            lead(rng)
        ),
        1 => format!("GITHUB_TOKEN={token}"),
        2 => format!("{} using token {token} for the API", lead(rng)),
        _ => format!("curl -H 'Authorization: token {token}' https://api.github.com/user"),
    };
    one("github_token", text, &token)
}

fn slack_token(rng: &mut Rng) -> Sample {
    let token =
        format!("xoxb-{}-{}-{}", rng.text(DIGITS, 12), rng.text(DIGITS, 13), rng.text(ALNUM, 24));
    one("slack_token", format!("{} notifier token {token} loaded", lead(rng)), &token)
}

fn stripe_key(rng: &mut Rng) -> Sample {
    let key = format!(
        "{}_{}_{}",
        *rng.pick(&["sk", "rk"]),
        *rng.pick(&["live", "test"]),
        rng.text(ALNUM, 24)
    );
    one("stripe_key", format!("{} stripe client created with {key}", lead(rng)), &key)
}

fn google_api_key(rng: &mut Rng) -> Sample {
    let key = format!("AIza{}", rng.text(BASE64_URL, 35));
    one("google_api_key", format!("GET https://maps.example.com/api?key={key}&q=x"), &key)
}

fn jwt(rng: &mut Rng) -> Sample {
    let header = format!("eyJ{}", rng.text_between(BASE64_URL, 16, 28));
    let payload = format!("eyJ{}", rng.text_between(BASE64_URL, 40, 140));
    let signature = rng.text(BASE64_URL, 43);
    let token = format!("{header}.{payload}.{signature}");
    let text = match rng.below(3) {
        0 => format!("{} session token {token} expired", lead(rng)),
        1 => format!("cookie: session={token}; path=/"),
        _ => format!("{} {token}", lead(rng)),
    };
    one("jwt", text, &token)
}

fn private_key(rng: &mut Rng) -> Sample {
    let label =
        *rng.pick(&["PRIVATE KEY", "RSA PRIVATE KEY", "EC PRIVATE KEY", "OPENSSH PRIVATE KEY"]);
    let lines: Vec<String> = (0..rng.range(5, 25)).map(|_| rng.text(BASE64, 64)).collect();
    let body = lines.join("\n");
    let text = format!(
        "{} loading key\n-----BEGIN {label}-----\n{body}\n-----END {label}-----\n{} loaded",
        lead(rng),
        lead(rng)
    );
    Sample { kind: "private_key", text, secrets: lines }
}

fn basic_auth(rng: &mut Rng) -> Sample {
    let blocks = rng.range(4, 12);
    let encoded = rng.text(BASE64, blocks * 4);
    let text = match rng.below(3) {
        0 => format!("Authorization: Basic {encoded}"),
        1 => format!("curl -H \"Authorization: Basic {encoded}\" https://api.example.com/v1/items"),
        _ => format!("{} sent Basic {encoded} to the proxy", lead(rng)),
    };
    one("basic_auth", text, &encoded)
}

fn bearer(rng: &mut Rng) -> Sample {
    let token = match rng.below(3) {
        0 => rng.text_between(BASE64_URL, 24, 60),
        1 => rng.text(HEX_LOWER, 40),
        _ => format!("{}.{}", rng.text(BASE64_URL, 20), rng.text(BASE64_URL, 30)),
    };
    let text = match rng.below(3) {
        0 => format!("Authorization: Bearer {token}"),
        1 => format!("{} upstream rejected Bearer {token} with 401", lead(rng)),
        _ => format!("curl -H 'authorization: bearer {token}' https://api.example.com/x"),
    };
    one("bearer", text, &token)
}

fn url_password(rng: &mut Rng) -> Sample {
    let password = rng.text_between(ALNUM, 8, 24);
    let scheme = *rng.pick(&["postgres", "mysql", "redis", "amqp", "mongodb", "https", "ftp"]);
    let user = kebab(rng, 1);
    let host = format!("{}.example.com", kebab(rng, 1));
    let text = format!(
        "{} connecting to {scheme}://{user}:{password}@{host}:5432/{}",
        lead(rng),
        snake(rng, 1)
    );
    one("url_password", text, &password)
}

fn keyed_value(rng: &mut Rng) -> String {
    match rng.below(3) {
        0 => rng.text_between(ALNUM, 8, 20),
        1 => rng.text_between(PASSWORD, 10, 24),
        _ => format!("{}{}!", rng.text("abcdefghijklmnopqrstuvwxyz", 8), rng.number(10, 99)),
    }
}

fn keyed_name(rng: &mut Rng) -> &'static str {
    rng.pick(&[
        "password",
        "PASSWORD",
        "db_password",
        "DB_PASSWORD",
        "secret",
        "client_secret",
        "api_key",
        "API_KEY",
        "token",
        "access_token",
        "auth_token",
        "refresh_token",
        "passwd",
        "private_key",
        "secret_key",
    ])
}

fn keyed_env(rng: &mut Rng) -> Sample {
    let value = keyed_value(rng);
    let name = keyed_name(rng);
    let text = match rng.below(3) {
        0 => format!("export {name}={value}"),
        1 => format!("{} starting with {name}={value} and workers=4", lead(rng)),
        _ => format!("{name}={value} ./run.sh --verbose"),
    };
    one("keyed_env", text, &value)
}

fn keyed_json(rng: &mut Rng) -> Sample {
    let value = keyed_value(rng).replace(['"', '\\'], "x");
    let name = keyed_name(rng);
    let text = match rng.below(3) {
        0 => format!("{{\"user\": \"deploy\", \"{name}\": \"{value}\", \"port\": 5432}}"),
        1 => format!("{} request body {{\"{name}\":\"{value}\"}}", lead(rng)),
        _ => format!("{{\"level\":\"info\",\"msg\":\"login\",\"{name}\":\"{value}\"}}"),
    };
    one("keyed_json", text, &value)
}

fn keyed_yaml(rng: &mut Rng) -> Sample {
    let value = rng.text_between(ALNUM, 8, 24);
    let name = keyed_name(rng);
    let text = format!("database:\n  host: db.example.com\n  {name}: {value}\n  port: 5432");
    one("keyed_yaml", text, &value)
}

fn keyed_query(rng: &mut Rng) -> Sample {
    let value = rng.text_between(ALNUM, 8, 30);
    let name = *rng.pick(&["password", "token", "api_key", "access_token", "secret", "sig"]);
    let text =
        format!("GET /callback?state={}&{name}={value}&next=/home HTTP/1.1", rng.number(1, 99999));
    one("keyed_query", text, &value)
}

fn keyed_flag(rng: &mut Rng) -> Sample {
    let value = keyed_value(rng).replace([' ', '\''], "x");
    let flag = *rng.pick(&["--password", "--token", "--secret", "--api-key"]);
    let text = format!(
        "exec: /usr/bin/{} --host db.example.com {flag} {value} --retries 3",
        kebab(rng, 1)
    );
    one("keyed_flag", text, &value)
}

fn keyed_connection_string(rng: &mut Rng) -> Sample {
    let value = rng.text_between(ALNUM, 8, 20);
    let text = format!(
        "Server=db-{}.example.com;Database=orders;User Id=app;Password={value};Encrypt=true",
        rng.number(1, 20)
    );
    one("keyed_connection_string", text, &value)
}

fn keyed_header(rng: &mut Rng) -> Sample {
    let value = rng.text_between(BASE64_URL, 16, 48);
    let name = *rng.pick(&[
        "Authorization",
        "authorization",
        "Proxy-Authorization",
        "X-Api-Key",
        "Cookie",
    ]);
    let text = format!("> {name}: {value}\n> Accept: */*");
    one("keyed_header", text, &value)
}

fn bare_base64_short(rng: &mut Rng) -> Sample {
    let secret = rng.text_between(BASE64, 28, 40);
    one("bare_base64_28_40", sentence_around(rng, &secret), &secret)
}

fn bare_base64_long(rng: &mut Rng) -> Sample {
    let secret = rng.text_between(BASE64, 41, 64);
    one("bare_base64_41_64", sentence_around(rng, &secret), &secret)
}

fn bare_base64url(rng: &mut Rng) -> Sample {
    let secret = rng.text_between(BASE64_URL, 32, 64);
    one("bare_base64url_32_64", sentence_around(rng, &secret), &secret)
}

fn bare_hex(rng: &mut Rng, length: usize, kind: &'static str) -> Sample {
    let secret = rng.hex(length);
    one(kind, sentence_around(rng, &secret), &secret)
}

fn bare_password(rng: &mut Rng) -> Sample {
    let secret = format!("{}{}", rng.text("abcdefghijklmnopqrstuvwxyz", 7), rng.number(100, 999));
    one("bare_password", sentence_around(rng, &secret), &secret)
}

pub fn generate(rng: &mut Rng, kind: &str) -> Sample {
    match kind {
        "aws_access_key" => aws_access_key(rng),
        "aws_secret_keyed" => aws_secret_keyed(rng),
        "aws_secret_bare" => aws_secret_bare(rng),
        "github_token" => github_token(rng),
        "slack_token" => slack_token(rng),
        "stripe_key" => stripe_key(rng),
        "google_api_key" => google_api_key(rng),
        "jwt" => jwt(rng),
        "private_key" => private_key(rng),
        "basic_auth" => basic_auth(rng),
        "bearer" => bearer(rng),
        "url_password" => url_password(rng),
        "keyed_env" => keyed_env(rng),
        "keyed_json" => keyed_json(rng),
        "keyed_yaml" => keyed_yaml(rng),
        "keyed_query" => keyed_query(rng),
        "keyed_flag" => keyed_flag(rng),
        "keyed_connection_string" => keyed_connection_string(rng),
        "keyed_header" => keyed_header(rng),
        "bare_base64_28_40" => bare_base64_short(rng),
        "bare_base64_41_64" => bare_base64_long(rng),
        "bare_base64url_32_64" => bare_base64url(rng),
        "bare_hex_32" => bare_hex(rng, 32, "bare_hex_32"),
        "bare_hex_64" => bare_hex(rng, 64, "bare_hex_64"),
        "bare_password" => bare_password(rng),
        other => unreachable!("unknown corpus kind {other}"),
    }
}
