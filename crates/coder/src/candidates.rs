use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use sysora_code::Language;

pub const MAX_PATHS: usize = 48;
pub const MAX_IDENTIFIERS: usize = 96;
pub const MAX_MESSAGES: usize = 16;
pub const MAX_KEYS: usize = 32;
pub const MAX_COMMANDS: usize = 8;
const MAX_LINES: usize = 4_000;
const MAX_MESSAGE_BYTES: usize = 120;
const MAX_WORD_BYTES: usize = 120;
const MAX_PATH_BYTES: usize = 300;
const DATA_EXTENSIONS: [&str; 12] = [
    "toml",
    "yaml",
    "yml",
    "json",
    "ini",
    "cfg",
    "conf",
    "env",
    "properties",
    "xml",
    "lock",
    "txt",
];
const MAX_COMMAND_WORDS: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PathMention {
    pub text: String,
    pub line: Option<u32>,
    pub function: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Extracted {
    pub paths: Vec<PathMention>,
    pub identifiers: Vec<String>,
    pub messages: Vec<String>,
    pub keys: Vec<String>,
    pub commands: Vec<Vec<String>>,
    pub truncated: bool,
}

impl Extracted {
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
            && self.identifiers.is_empty()
            && self.messages.is_empty()
            && self.keys.is_empty()
            && self.commands.is_empty()
    }
}

struct Patterns {
    quoted_frame: Regex,
    path: Regex,
    identifier: Regex,
    compound: Regex,
    call: Regex,
    errorish: Regex,
    stamp: Regex,
    level: Regex,
    quoted: Regex,
    upper_key: Regex,
    flag: Regex,
    snake_key: Regex,
    command: Regex,
}

impl Patterns {
    fn build() -> Result<Self, regex::Error> {
        Ok(Self {
            quoted_frame: Regex::new(
                r#"File "(?P<path>[^"\n]+)", line (?P<line>[0-9]{1,7})(?:, in (?P<function>[A-Za-z0-9_<>.$]+))?"#,
            )?,
            path: Regex::new(
                r"(?P<path>(?:\.{0,2}/)?(?:[A-Za-z0-9_.@+~-]+/)*[A-Za-z0-9_@+~-][A-Za-z0-9_.@+~-]*\.[A-Za-z][A-Za-z0-9]{0,5})(?::(?P<line>[0-9]{1,7}))?(?::[0-9]{1,5})?",
            )?,
            identifier: Regex::new(r"[A-Za-z_][A-Za-z0-9_]{2,63}")?,
            compound: Regex::new(
                r"\b(?:[a-z][a-z0-9]*(?:_[a-z0-9]+)+|[a-z][a-z0-9]*(?:[A-Z][a-z0-9]+)+|(?:[A-Z][a-z0-9]+){2,})\b",
            )?,
            call: Regex::new(r"(?P<name>[A-Za-z_][A-Za-z0-9_]{2,63})\(")?,
            errorish: Regex::new(
                r"(?i)\b(error|err|fatal|panic(?:ked)?|exception|traceback|failed|failure|warn(?:ing)?|critical|denied|refused|timeout|timed out|cannot|can't|unable|invalid|unexpected|overflow|leak|exhausted|out of memory)\b",
            )?,
            stamp: Regex::new(
                r"^\s*\[?[0-9]{4}-[0-9]{2}-[0-9]{2}[T ][0-9]{2}:[0-9]{2}:[0-9]{2}(?:[.,][0-9]+)?(?:Z|[+-][0-9]{2}:?[0-9]{2})?\]?",
            )?,
            level: Regex::new(
                r"(?i)^\s*[\[(]?(?:error|err|fatal|warn(?:ing)?|info|debug|critical|trace)[\])]?:?\s*",
            )?,
            quoted: Regex::new(r#"["'`](?P<text>[^"'`\n]{8,120})["'`]"#)?,
            upper_key: Regex::new(r"\b[A-Z][A-Z0-9]*(?:_[A-Z0-9]+)+\b")?,
            flag: Regex::new(r"--[a-z][a-z0-9]*(?:-[a-z0-9]+)*")?,
            snake_key: Regex::new(
                r"\b(?P<key>[a-z][a-z0-9]*(?:_[a-z0-9]+)+|[a-z][a-z0-9_]*(?:\.[a-z][a-z0-9_]*){1,4})\s*(?:=|:)\s*\S",
            )?,
            command: Regex::new(r"^\s*(?:\$|cmd:|command:|cmdline:|Command:)\s+(?P<line>\S.*)$")?,
        })
    }
}

static PATTERNS: LazyLock<Option<Patterns>> = LazyLock::new(|| Patterns::build().ok());

fn push_unique(
    list: &mut Vec<String>,
    seen: &mut BTreeSet<String>,
    text: &str,
    limit: usize,
) -> bool {
    if seen.contains(text) {
        return false;
    }
    if list.len() >= limit {
        return true;
    }
    seen.insert(text.to_owned());
    list.push(text.to_owned());
    false
}

fn plausible_path(path: &str) -> bool {
    if path.len() > MAX_PATH_BYTES {
        return false;
    }
    let Some((_, extension)) = path.rsplit_once('.') else {
        return false;
    };
    path.contains('/')
        || Language::from_extension(extension).is_some()
        || DATA_EXTENSIONS.iter().any(|known| known.eq_ignore_ascii_case(extension))
}

fn has_digit_or_slash(word: &str) -> bool {
    word.chars().any(|character| character.is_ascii_digit() || character == '/')
}

fn segments(patterns: &Patterns, line: &str) -> Vec<String> {
    let without_stamp = patterns.stamp.replace(line, "");
    let without_level = patterns.level.replace(&without_stamp, "");
    let mut found = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    let flush = |current: &mut Vec<&str>, found: &mut Vec<String>| {
        let text = current.join(" ");
        if current.len() >= 3 && text.len() >= 14 {
            found.push(text.chars().take(MAX_MESSAGE_BYTES).collect());
        }
        current.clear();
    };
    let mut depth = 0usize;
    for word in without_level.split_whitespace() {
        let opens = word.chars().filter(|character| matches!(character, '(' | '[' | '{')).count();
        let closes = word.chars().filter(|character| matches!(character, ')' | ']' | '}')).count();
        if depth > 0 || opens > 0 {
            flush(&mut current, &mut found);
            depth = (depth + opens).saturating_sub(closes);
            continue;
        }
        if has_digit_or_slash(word) || word.len() > 40 {
            flush(&mut current, &mut found);
        } else {
            current.push(word.trim_matches(|character: char| matches!(character, ':' | ',' | ';')));
        }
    }
    flush(&mut current, &mut found);
    found
}

fn frame_line(patterns: &Patterns, line: &str) -> bool {
    patterns.path.captures(line).is_some_and(|captures| captures.name("line").is_some())
        || line.trim_start().starts_with("at ")
        || line.contains(" in ")
}

struct Collector<'a> {
    patterns: &'a Patterns,
    out: Extracted,
    seen_paths: BTreeSet<String>,
    seen_identifiers: BTreeSet<String>,
    seen_messages: BTreeSet<String>,
    seen_keys: BTreeSet<String>,
}

impl<'a> Collector<'a> {
    fn new(patterns: &'a Patterns) -> Self {
        Self {
            patterns,
            out: Extracted::default(),
            seen_paths: BTreeSet::new(),
            seen_identifiers: BTreeSet::new(),
            seen_messages: BTreeSet::new(),
            seen_keys: BTreeSet::new(),
        }
    }

    fn add_path(&mut self, mention: PathMention) {
        let key = format!("{}:{}", mention.text, mention.line.unwrap_or(0));
        if !plausible_path(&mention.text) || !self.seen_paths.insert(key) {
            return;
        }
        if self.out.paths.len() >= MAX_PATHS {
            self.out.truncated = true;
        } else {
            self.out.paths.push(mention);
        }
    }

    fn add_identifier(&mut self, name: &str) {
        let full = push_unique(
            &mut self.out.identifiers,
            &mut self.seen_identifiers,
            name,
            MAX_IDENTIFIERS,
        );
        self.out.truncated |= full;
    }

    fn add_message(&mut self, message: &str) {
        let full =
            push_unique(&mut self.out.messages, &mut self.seen_messages, message, MAX_MESSAGES);
        self.out.truncated |= full;
    }

    fn add_key(&mut self, key: &str) {
        let full = push_unique(&mut self.out.keys, &mut self.seen_keys, key, MAX_KEYS);
        self.out.truncated |= full;
    }

    fn paths(&mut self, line: &str) {
        let quoted = self.patterns.quoted_frame.captures(line);
        if let Some(captures) = &quoted {
            self.add_path(PathMention {
                text: captures["path"].to_owned(),
                line: captures["line"].parse().ok(),
                function: captures.name("function").map(|name| name.as_str().to_owned()),
            });
        }
        for captures in self.patterns.path.captures_iter(line) {
            let path = captures["path"].to_owned();
            if quoted.is_some() && line.contains(&format!("\"{path}\"")) {
                continue;
            }
            let number = captures.name("line").and_then(|found| found.as_str().parse().ok());
            self.add_path(PathMention { text: path, line: number, function: None });
        }
    }

    fn identifiers(&mut self, line: &str) {
        let frame = frame_line(self.patterns, line);
        if !frame && !self.patterns.errorish.is_match(line) {
            return;
        }
        for captures in self.patterns.call.captures_iter(line) {
            self.add_identifier(&captures["name"]);
        }
        let without_paths = self.patterns.path.replace_all(line, " ");
        if frame {
            for found in self.patterns.identifier.find_iter(&without_paths) {
                self.add_identifier(found.as_str());
            }
        }
        for found in self.patterns.compound.find_iter(&without_paths) {
            if found.len() >= 4 && found.len() <= MAX_WORD_BYTES {
                self.add_identifier(found.as_str());
            }
        }
    }

    fn messages(&mut self, line: &str) {
        if !self.patterns.errorish.is_match(line) {
            return;
        }
        for message in segments(self.patterns, line) {
            self.add_message(&message);
        }
        for captures in self.patterns.quoted.captures_iter(line) {
            let value = captures["text"].trim();
            if value.split_whitespace().count() >= 2 {
                self.add_message(value);
            }
        }
    }

    fn keys(&mut self, line: &str) {
        let patterns = self.patterns;
        for found in patterns.upper_key.find_iter(line).chain(patterns.flag.find_iter(line)) {
            if found.as_str().len() >= 4 {
                self.add_key(found.as_str());
            }
        }
        for captures in patterns.snake_key.captures_iter(line) {
            self.add_key(&captures["key"]);
        }
    }

    fn command(&mut self, line: &str) {
        let Some(captures) = self.patterns.command.captures(line) else {
            return;
        };
        if self.out.commands.len() >= MAX_COMMANDS {
            self.out.truncated = true;
            return;
        }
        let words: Vec<String> = captures["line"]
            .split_whitespace()
            .take(MAX_COMMAND_WORDS)
            .map(|word| word.chars().take(MAX_WORD_BYTES).collect())
            .collect();
        for word in &words {
            for found in self.patterns.path.captures_iter(word) {
                self.add_path(PathMention {
                    text: found["path"].to_owned(),
                    line: None,
                    function: None,
                });
            }
        }
        self.out.commands.push(words);
    }
}

pub fn extract(text: &str) -> Extracted {
    let Some(patterns) = PATTERNS.as_ref() else {
        return Extracted { truncated: true, ..Extracted::default() };
    };
    let mut collector = Collector::new(patterns);
    for (index, line) in text.lines().enumerate() {
        if index >= MAX_LINES {
            collector.out.truncated = true;
            break;
        }
        collector.paths(line);
        collector.identifiers(line);
        collector.messages(line);
        collector.keys(line);
        collector.command(line);
    }
    collector.out
}

#[cfg(test)]
mod tests {
    use super::{Extracted, MAX_PATHS, Patterns, extract};

    #[test]
    fn every_pattern_compiles() {
        let built = Patterns::build();
        assert!(built.is_ok(), "{:?}", built.err());
    }

    fn texts(extracted: &Extracted) -> Vec<&str> {
        extracted.paths.iter().map(|mention| mention.text.as_str()).collect()
    }

    #[test]
    fn a_python_traceback_yields_paths_lines_and_functions() {
        let text = "Traceback (most recent call last):\n  File \"/srv/app/current/pool/worker.py\", line 88, in drain_queue\n    item = self.queue.get()\nKeyError: 'job'";
        let found = extract(text);
        let first = &found.paths[0];
        assert_eq!(first.text, "/srv/app/current/pool/worker.py");
        assert_eq!(first.line, Some(88));
        assert_eq!(first.function.as_deref(), Some("drain_queue"));
        assert_eq!(found.paths.len(), 1);
    }

    #[test]
    fn a_rust_panic_a_node_stack_a_go_trace_and_a_java_trace_yield_paths() {
        let text = "thread 'main' panicked at src/cache/store.rs:42:9:\ncalled `Option::unwrap()` on a `None` value\n    at Object.refresh (/app/lib/cache.js:120:15)\n\tmain.go:77 +0x1d\n\tat com.example.Pool.close(Pool.java:210)";
        let found = extract(text);
        let paths = texts(&found);
        assert!(paths.contains(&"src/cache/store.rs"));
        assert!(paths.contains(&"/app/lib/cache.js"));
        assert!(paths.contains(&"main.go"));
        assert!(paths.contains(&"Pool.java"));
        let rust = found.paths.iter().find(|mention| mention.text == "src/cache/store.rs").unwrap();
        assert_eq!(rust.line, Some(42));
    }

    #[test]
    fn identifiers_come_from_frames_and_calls_and_not_from_prose() {
        let text = "ERROR worker stalled in refresh_cache(\n    at flushBuffers (/app/io.js:3:1)\nthe quick brown fox";
        let found = extract(text);
        assert!(found.identifiers.contains(&"refresh_cache".to_owned()));
        assert!(found.identifiers.contains(&"flushBuffers".to_owned()));
        assert!(!found.identifiers.contains(&"quick".to_owned()));
    }

    #[test]
    fn compound_names_in_an_error_line_are_identifiers_and_plain_words_are_not() {
        let found = extract(
            "error: window_total returned 5, ConnectionPool exhausted, flushBuffers failed, the Pool is full",
        );
        for expected in ["window_total", "ConnectionPool", "flushBuffers"] {
            assert!(
                found.identifiers.contains(&expected.to_owned()),
                "{expected}: {:?}",
                found.identifiers
            );
        }
        for prose in ["returned", "Pool", "exhausted", "error", "full"] {
            assert!(!found.identifiers.contains(&prose.to_owned()), "{prose}");
        }
        assert_eq!(extract("window_total changed yesterday").identifiers.len(), 0);
    }

    #[test]
    fn log_messages_keep_the_constant_words_and_drop_numbers_and_stamps() {
        let text = "2026-12-20T10:15:03Z ERROR connection pool exhausted while waiting for a free slot (pid 3411)";
        let found = extract(text);
        assert!(
            found.messages.iter().any(|message| message == "connection pool exhausted while waiting for a free slot"),
            "{:?}",
            found.messages
        );
    }

    #[test]
    fn quoted_messages_and_configuration_keys_are_found() {
        let text = "WARN \"retry budget spent\" for MAX_RETRY_BUDGET, started with --max-open-files\npool_size = 4\nlimits.max_connections: 100";
        let found = extract(text);
        assert!(found.messages.contains(&"retry budget spent".to_owned()));
        for key in ["MAX_RETRY_BUDGET", "--max-open-files", "pool_size", "limits.max_connections"] {
            assert!(found.keys.contains(&key.to_owned()), "{key}: {:?}", found.keys);
        }
    }

    #[test]
    fn command_lines_keep_their_words_and_contribute_script_paths() {
        let found = extract("$ python tools/rebuild_index.py --force\nnothing else");
        assert_eq!(found.commands.len(), 1);
        assert_eq!(found.commands[0][0], "python");
        assert!(texts(&found).contains(&"tools/rebuild_index.py"));
    }

    #[test]
    fn extraction_is_bounded_and_says_when_it_stopped() {
        let lines: Vec<String> =
            (0..500).map(|index| format!("at fn{index} (src/f{index}.rs:{index}:1)")).collect();
        let text = lines.join("\n");
        let found = extract(&text);
        assert_eq!(found.paths.len(), MAX_PATHS);
        assert!(found.truncated);
    }

    #[test]
    fn text_without_facts_extracts_nothing() {
        assert!(extract("it is slow sometimes, please look").is_empty());
        assert!(extract("").is_empty());
    }

    #[test]
    fn hostile_input_does_not_hang_or_panic() {
        let long = "a/".repeat(5_000) + &"x".repeat(100_000);
        let started = std::time::Instant::now();
        let _ = extract(&long);
        let _ = extract(&"(".repeat(100_000));
        let _ = extract(&"\"".repeat(100_000));
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }
}
