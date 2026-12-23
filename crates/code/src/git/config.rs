#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct RepositoryConfig {
    pub format_version: u32,
    pub object_format: Option<String>,
    pub ref_storage: Option<String>,
    pub bare: Option<bool>,
}

impl RepositoryConfig {
    pub(crate) fn parse(text: &str) -> Self {
        let mut config = Self::default();
        let mut section = Section::Other;
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if let Some(header) = line.strip_prefix('[') {
                section = parse_section(header);
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim().to_ascii_lowercase();
            let value = clean_value(value);
            match (section, key.as_str()) {
                (Section::Core, "repositoryformatversion") => {
                    config.format_version = value.parse().unwrap_or(u32::MAX);
                }
                (Section::Core, "bare") => config.bare = parse_bool(&value),
                (Section::Extensions, "objectformat") => {
                    config.object_format = Some(value.to_ascii_lowercase());
                }
                (Section::Extensions, "refstorage") => {
                    config.ref_storage = Some(value.to_ascii_lowercase());
                }
                _ => {}
            }
        }
        config
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Core,
    Extensions,
    Other,
}

fn parse_section(header: &str) -> Section {
    let name = header.split([']', ' ', '\t', '"']).next().unwrap_or_default().to_ascii_lowercase();
    let has_subsection = header.contains('"');
    match (name.as_str(), has_subsection) {
        ("core", false) => Section::Core,
        ("extensions", false) => Section::Extensions,
        _ => Section::Other,
    }
}

fn clean_value(raw: &str) -> String {
    let mut value = String::new();
    let mut quoted = false;
    for character in raw.trim().chars() {
        match character {
            '"' => quoted = !quoted,
            '#' | ';' if !quoted => break,
            other => value.push(other),
        }
    }
    value.trim().to_owned()
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::RepositoryConfig;

    #[test]
    fn the_keys_that_matter_are_read_and_everything_else_is_ignored() {
        let text = "[core]\n\trepositoryformatversion = 1\n\tbare = false\n\tfsmonitor = /usr/bin/evil\n\thooksPath = /tmp/hooks\n[extensions]\n\tobjectFormat = SHA256 ; trailing\n\trefStorage = \"reftable\"\n[remote \"origin\"]\n\turl = https://example.com/x.git\n[filter \"lfs\"]\n\tsmudge = evil\n[include]\n\tpath = /etc/passwd\n";
        let config = RepositoryConfig::parse(text);
        assert_eq!(config.format_version, 1);
        assert_eq!(config.bare, Some(false));
        assert_eq!(config.object_format.as_deref(), Some("sha256"));
        assert_eq!(config.ref_storage.as_deref(), Some("reftable"));
    }

    #[test]
    fn a_subsection_never_counts_as_the_plain_section() {
        let config = RepositoryConfig::parse(
            "[core \"x\"]\nbare = true\n[extensions \"y\"]\nobjectformat = sha256\n",
        );
        assert_eq!(config, RepositoryConfig::default());
    }

    #[test]
    fn a_missing_or_odd_file_gives_the_defaults() {
        assert_eq!(RepositoryConfig::parse(""), RepositoryConfig::default());
        let odd =
            RepositoryConfig::parse("[core]\nrepositoryformatversion = banana\nbare = maybe\n");
        assert_eq!(odd.format_version, u32::MAX);
        assert_eq!(odd.bare, None);
        let garbage = RepositoryConfig::parse("\u{0}\u{1}[[[\n=\n[\n");
        assert_eq!(garbage, RepositoryConfig::default());
    }
}
