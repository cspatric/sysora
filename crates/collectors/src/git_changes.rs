use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sysora_telemetry::{Labels, Reason, ReasonCode, Sample, lossy_f64};

use crate::buffer::SampleBuffer;
use crate::optional_metric::{GIT_HEAD_AGE_SECONDS, GIT_HEAD_DETACHED};
use crate::{CollectContext, CollectError, Collector};

pub const MAX_REPOSITORIES: usize = 4;
const MAX_NAME: usize = 32;
const MAX_HEAD_BYTES: u64 = 4_096;
const TAIL_BYTES: u64 = 65_536;

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GitRepository {
    pub name: String,
    pub path: PathBuf,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GitSettings {
    pub repositories: Vec<GitRepository>,
}

impl GitSettings {
    pub fn validate(&self) -> Result<(), String> {
        if self.repositories.len() > MAX_REPOSITORIES {
            return Err(format!("at most {MAX_REPOSITORIES} repositories are allowed"));
        }
        for (index, repository) in self.repositories.iter().enumerate() {
            let name = &repository.name;
            let name_ok = !name.is_empty()
                && name.len() <= MAX_NAME
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            if !name_ok {
                return Err(format!(
                    "repository {index}: the name must be 1 to {MAX_NAME} letters, digits, '_' or '-'"
                ));
            }
            if !repository.path.is_absolute() {
                return Err(format!("repository {index}: the path must be absolute"));
            }
            if self.repositories[..index].iter().any(|other| other.name == *name) {
                return Err(format!("repository {index}: the name is used twice"));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Head {
    pub(crate) detached: bool,
}

fn is_object_id(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(crate) fn parse_head(text: &str) -> Option<Head> {
    let line = text.lines().next()?.trim();
    if let Some(target) = line.strip_prefix("ref:") {
        return (!target.trim().is_empty()).then_some(Head { detached: false });
    }
    is_object_id(line).then_some(Head { detached: true })
}

pub(crate) fn last_move(reflog: &str) -> Option<u64> {
    let line = reflog.lines().rev().find(|line| !line.trim().is_empty())?;
    let identity = line.split('\t').next()?;
    let mut tokens = identity.split_whitespace();
    let (old, new) = (tokens.next()?, tokens.next()?);
    if !is_object_id(old) || !is_object_id(new) {
        return None;
    }
    let mut rest: Vec<&str> = tokens.collect();
    let _zone = rest.pop()?;
    rest.pop()?.parse().ok()
}

fn tail(path: &Path) -> Result<String, CollectError> {
    let mut file = File::open(path).map_err(|error| CollectError::read(path, error))?;
    let length = file.metadata().map_err(|error| CollectError::read(path, error))?.len();
    let start = length.saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(start)).map_err(|error| CollectError::read(path, error))?;
    let mut bytes = Vec::new();
    file.take(TAIL_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|error| CollectError::read(path, error))?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Ok(if start > 0 {
        text.split_once('\n').map_or(String::new(), |(_, rest)| rest.to_owned())
    } else {
        text
    })
}

fn head_text(path: &Path) -> Result<String, CollectError> {
    let file = File::open(path).map_err(|error| CollectError::read(path, error))?;
    let mut text = String::new();
    file.take(MAX_HEAD_BYTES)
        .read_to_string(&mut text)
        .map_err(|error| CollectError::read(path, error))?;
    Ok(text)
}

#[derive(Clone, Debug, Default)]
pub struct GitChangesCollector {
    settings: GitSettings,
}

impl GitChangesCollector {
    pub fn new(settings: GitSettings) -> Self {
        Self { settings }
    }
}

impl Collector for GitChangesCollector {
    fn name(&self) -> &'static str {
        "git-changes"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        if self.settings.repositories.is_empty() {
            return Err(CollectError::Unsupported("no repository is listed".to_owned()));
        }
        self.settings.validate().map_err(CollectError::Unsupported)?;
        let now = context.at.as_unix_millis() / 1_000;
        let mut buffer = SampleBuffer::new(context.at);
        let mut failed = 0;
        let mut first_error = None;
        for repository in &self.settings.repositories {
            let root = context.paths.host_path(&repository.path);
            let git = if root.join(".git").is_dir() { root.join(".git") } else { root };
            let labels = Labels::single("repo", repository.name.clone());
            let outcome = head_text(&git.join("HEAD")).and_then(|text| {
                parse_head(&text).ok_or_else(|| {
                    CollectError::parse(&git.join("HEAD"), "not a reference or an object id")
                })
            });
            match outcome {
                Ok(head) => {
                    buffer.labeled(&GIT_HEAD_DETACHED, &labels, f64::from(u8::from(head.detached)));
                    if let Some(at) =
                        tail(&git.join("logs/HEAD")).ok().as_deref().and_then(last_move)
                    {
                        let age = i128::from(now) - i128::from(at);
                        buffer.labeled(
                            &GIT_HEAD_AGE_SECONDS,
                            &labels,
                            lossy_f64(u64::try_from(age.max(0)).unwrap_or(0)),
                        );
                    }
                }
                Err(error) => {
                    failed += 1;
                    first_error.get_or_insert(error);
                }
            }
        }
        if failed == self.settings.repositories.len() {
            return Err(first_error.unwrap_or_else(|| {
                CollectError::Unsupported("no repository could be read".to_owned())
            }));
        }
        if failed > 0 {
            let detail = format!("{failed} repositories could not be read");
            context.notes().degrade(Reason::new(ReasonCode::Malformed, detail));
        }
        Ok(buffer.finish())
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write;
    use std::fs;
    use std::path::PathBuf;

    use sysora_telemetry::CapabilityState;

    use super::{GitChangesCollector, GitRepository, GitSettings, last_move, parse_head};
    use crate::Collector;
    use crate::testing::{FakeHost, degradations, has, value_where};

    const A: &str = "1111111111111111111111111111111111111111";
    const B: &str = "2222222222222222222222222222222222222222";

    fn settings(names: &[&str]) -> GitSettings {
        GitSettings {
            repositories: names
                .iter()
                .map(|name| GitRepository {
                    name: (*name).to_owned(),
                    path: PathBuf::from(format!("/srv/{name}")),
                })
                .collect(),
        }
    }

    fn repository(host: &FakeHost, name: &str, head: &str, reflog: Option<&str>) {
        let git = host.paths().host_path(format!("/srv/{name}/.git"));
        fs::create_dir_all(git.join("logs")).unwrap();
        fs::write(git.join("HEAD"), head).unwrap();
        if let Some(reflog) = reflog {
            fs::write(git.join("logs/HEAD"), reflog).unwrap();
        }
    }

    #[test]
    fn head_is_an_attached_reference_or_a_detached_object_id() {
        assert_eq!(parse_head("ref: refs/heads/main\n").map(|head| head.detached), Some(false));
        assert_eq!(parse_head(&format!("{A}\n")).map(|head| head.detached), Some(true));
        for bad in ["", "ref:\n", "zzzz\n", "1111\n"] {
            assert_eq!(parse_head(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_last_reflog_line_gives_only_the_time_never_the_name_or_the_message() {
        let log = format!(
            "{A} {B} A Person <person@example.com> 1700000000 +0000\tcommit: first\n{B} {A} A Person <person@example.com> 1700000600 -0300\tcheckout: moving\n"
        );
        assert_eq!(last_move(&log), Some(1_700_000_600));
        assert_eq!(last_move(""), None);
        assert_eq!(last_move("garbage line\n"), None);
        assert_eq!(last_move(&format!("{A} {B} 5 +0000\n")), None.or(Some(5)));
    }

    #[test]
    fn the_collector_reports_the_age_of_the_last_head_move_and_whether_it_is_detached() {
        let host = FakeHost::new();
        let log = format!("{A} {B} X <x@example.com> 1000 +0000\tcommit: x\n");
        repository(&host, "app", "ref: refs/heads/main\n", Some(&log));
        let samples =
            GitChangesCollector::new(settings(&["app"])).collect(&host.context(1_300)).unwrap();
        assert!(
            (value_where(&samples, "git.head_age_seconds", "repo", "app") - 300.0).abs() < 1e-9
        );
        assert!((value_where(&samples, "git.head_detached", "repo", "app")).abs() < 1e-9);
    }

    #[test]
    fn a_repository_without_a_reflog_reports_only_the_head_state() {
        let host = FakeHost::new();
        repository(&host, "app", &format!("{A}\n"), None);
        let samples =
            GitChangesCollector::new(settings(&["app"])).collect(&host.context(10)).unwrap();
        assert!(!has(&samples, "git.head_age_seconds"));
        assert!((value_where(&samples, "git.head_detached", "repo", "app") - 1.0).abs() < 1e-9);
    }

    #[test]
    fn a_future_timestamp_gives_an_age_of_zero() {
        let host = FakeHost::new();
        let log = format!("{A} {B} X <x@example.com> 9999 +0000\tc\n");
        repository(&host, "app", "ref: refs/heads/main\n", Some(&log));
        let samples =
            GitChangesCollector::new(settings(&["app"])).collect(&host.context(10)).unwrap();
        assert!(value_where(&samples, "git.head_age_seconds", "repo", "app").abs() < 1e-9);
    }

    #[test]
    fn one_unreadable_repository_degrades_the_round_and_all_unreadable_fails_it() {
        let host = FakeHost::new();
        repository(&host, "app", "ref: refs/heads/main\n", None);
        let context = host.context(10);
        let samples =
            GitChangesCollector::new(settings(&["app", "gone"])).collect(&context).unwrap();
        assert_eq!(samples.len(), 1);
        assert_eq!(degradations(&context).len(), 1);
        let error =
            GitChangesCollector::new(settings(&["gone"])).collect(&host.context(10)).unwrap_err();
        assert_eq!(error.capability().0, CapabilityState::Unsupported);
    }

    #[test]
    fn a_damaged_head_is_malformed() {
        let host = FakeHost::new();
        repository(&host, "app", "not a head\n", None);
        let error =
            GitChangesCollector::new(settings(&["app"])).collect(&host.context(10)).unwrap_err();
        assert_eq!(error.capability().0, CapabilityState::Degraded);
    }

    #[test]
    fn a_bare_repository_directory_is_read_in_place() {
        let host = FakeHost::new();
        let bare = host.paths().host_path("/srv/bare");
        fs::create_dir_all(&bare).unwrap();
        fs::write(bare.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let samples =
            GitChangesCollector::new(settings(&["bare"])).collect(&host.context(10)).unwrap();
        assert!(has(&samples, "git.head_detached"));
    }

    #[test]
    fn only_the_tail_of_a_large_reflog_is_read() {
        let host = FakeHost::new();
        let old = format!("{A} {B} X <x@example.com> 1 +0000\tc\n");
        let mut log = old.repeat(5_000);
        writeln!(log, "{B} {A} X <x@example.com> 5000 +0000\tc").unwrap();
        repository(&host, "app", "ref: refs/heads/main\n", Some(&log));
        let samples =
            GitChangesCollector::new(settings(&["app"])).collect(&host.context(5_100)).unwrap();
        assert!(
            (value_where(&samples, "git.head_age_seconds", "repo", "app") - 100.0).abs() < 1e-9
        );
    }

    #[test]
    fn the_settings_are_validated() {
        assert!(settings(&["a", "b"]).validate().is_ok());
        assert!(settings(&["a", "a"]).validate().is_err());
        assert!(settings(&["a b"]).validate().is_err());
        assert!(settings(&["a", "b", "c", "d", "e"]).validate().is_err());
        let relative = GitSettings {
            repositories: vec![GitRepository { name: "a".to_owned(), path: PathBuf::from("rel") }],
        };
        assert!(relative.validate().is_err());
        assert!(
            toml::from_str::<GitSettings>(
                "[[repositories]]\nname = \"a\"\npath = \"/x\"\nextra = 1\n"
            )
            .is_err()
        );
    }

    #[test]
    fn no_repository_is_unsupported() {
        let error =
            GitChangesCollector::default().collect(&FakeHost::new().context(0)).unwrap_err();
        assert_eq!(error.capability().0, CapabilityState::Unsupported);
    }
}
