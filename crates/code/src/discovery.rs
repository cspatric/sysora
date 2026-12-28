use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::git::{EntryType, GitError, ObjectId, Repository};
use crate::language::Language;
use crate::path::RelativePath;
use crate::root::{EntryKind, RootError, WalkLimits, WorkspaceRoot};
use crate::text::clip;

const MANIFESTS: &[(&str, &str)] = &[
    ("Cargo.toml", "cargo"),
    ("package.json", "npm"),
    ("pyproject.toml", "python"),
    ("setup.py", "python"),
    ("setup.cfg", "python"),
    ("requirements.txt", "python"),
    ("Pipfile", "python"),
    ("tox.ini", "python"),
    ("pytest.ini", "python"),
    ("go.mod", "go"),
    ("pom.xml", "maven"),
    ("build.gradle", "gradle"),
    ("build.gradle.kts", "gradle"),
    ("settings.gradle", "gradle"),
    ("settings.gradle.kts", "gradle"),
    ("CMakeLists.txt", "cmake"),
    ("Makefile", "make"),
    ("GNUmakefile", "make"),
    ("meson.build", "meson"),
    ("BUILD.bazel", "bazel"),
    ("MODULE.bazel", "bazel"),
    ("WORKSPACE", "bazel"),
    ("Gemfile", "bundler"),
    ("composer.json", "composer"),
    ("mix.exs", "mix"),
    ("Dockerfile", "container"),
    ("docker-compose.yml", "container"),
    ("compose.yaml", "container"),
    ("flake.nix", "nix"),
];
const LOCKFILES: &[&str] = &[
    "Cargo.lock",
    "package-lock.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "bun.lockb",
    "poetry.lock",
    "Pipfile.lock",
    "uv.lock",
    "go.sum",
    "Gemfile.lock",
    "composer.lock",
    "gradle.lockfile",
    "flake.lock",
];
const TEST_DIRECTORIES: &[&str] = &["tests", "test", "__tests__", "spec", "specs", "e2e"];
const CI_NAMES: &[&str] = &[
    ".gitlab-ci.yml",
    "Jenkinsfile",
    "azure-pipelines.yml",
    ".travis.yml",
    "bitbucket-pipelines.yml",
    ".drone.yml",
];
const EVIDENCE_LIMIT: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveryOptions {
    pub max_files: usize,
    pub max_manifest_bytes: u64,
    pub max_manifests: usize,
    pub max_items: usize,
}

impl Default for DiscoveryOptions {
    fn default() -> Self {
        Self {
            max_files: 200_000,
            max_manifest_bytes: 256 * 1024,
            max_manifests: 100,
            max_items: 100,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceFile {
    pub path: RelativePath,
    pub size: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LanguageShare {
    pub language: Language,
    pub files: usize,
    pub bytes: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Manifest {
    pub path: RelativePath,
    pub system: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TestLocation {
    pub path: RelativePath,
    pub files: usize,
    pub reason: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EntryPoint {
    pub path: RelativePath,
    pub evidence: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CommandCandidate {
    pub argv: Vec<String>,
    pub directory: Option<RelativePath>,
    pub source: RelativePath,
    pub evidence: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Discovery {
    pub languages: Vec<LanguageShare>,
    pub manifests: Vec<Manifest>,
    pub lockfiles: Vec<RelativePath>,
    pub test_locations: Vec<TestLocation>,
    pub entry_points: Vec<EntryPoint>,
    pub build_commands: Vec<CommandCandidate>,
    pub test_commands: Vec<CommandCandidate>,
    pub ci_files: Vec<RelativePath>,
    pub files_seen: usize,
    pub truncated: bool,
}

#[derive(Default)]
struct Facts {
    build: Vec<CommandCandidate>,
    test: Vec<CommandCandidate>,
    entries: Vec<EntryPoint>,
    workspace_root: bool,
}

type Reader<'a> = &'a dyn Fn(&RelativePath, u64) -> Option<Vec<u8>>;

fn command(argv: &[&str], source: &RelativePath, evidence: impl AsRef<str>) -> CommandCandidate {
    CommandCandidate {
        argv: argv.iter().map(|part| (*part).to_owned()).collect(),
        directory: source.parent(),
        source: source.clone(),
        evidence: clip(evidence.as_ref(), EVIDENCE_LIMIT),
    }
}

fn sibling(names: &BTreeSet<&RelativePath>, of: &RelativePath, name: &str) -> bool {
    let path = match of.parent() {
        Some(parent) => parent.join(name),
        None => RelativePath::parse(name),
    };
    path.is_ok_and(|path| names.contains(&path))
}

fn relative_to(of: &RelativePath, target: &str) -> Option<RelativePath> {
    let target = target.strip_prefix("./").unwrap_or(target);
    match of.parent() {
        Some(parent) => target.split('/').try_fold(parent, |path, part| path.join(part)).ok(),
        None => RelativePath::parse(target).ok(),
    }
}

fn text_of(bytes: Option<&[u8]>) -> Option<&str> {
    bytes.and_then(|bytes| std::str::from_utf8(bytes).ok())
}

fn cargo_facts(path: &RelativePath, bytes: Option<&[u8]>) -> Facts {
    let mut facts = Facts::default();
    let Some(table) = text_of(bytes).and_then(|text| text.parse::<toml::Table>().ok()) else {
        return facts;
    };
    let workspace = table.contains_key("workspace");
    if !workspace && !table.contains_key("package") {
        return facts;
    }
    facts.workspace_root = workspace;
    let (test, build): (&[&str], &[&str]) = if workspace {
        (&["cargo", "test", "--workspace"], &["cargo", "build", "--workspace"])
    } else {
        (&["cargo", "test"], &["cargo", "build"])
    };
    let evidence =
        if workspace { "Cargo.toml declares a workspace" } else { "Cargo.toml declares a package" };
    facts.test.push(command(test, path, evidence));
    facts.build.push(command(build, path, evidence));
    if let Some(binaries) = table.get("bin").and_then(toml::Value::as_array) {
        for binary in binaries.iter().filter_map(toml::Value::as_table) {
            let declared = binary.get("path").and_then(toml::Value::as_str);
            let name = binary.get("name").and_then(toml::Value::as_str);
            let target = match (declared, name) {
                (Some(declared), _) => relative_to(path, declared),
                (None, Some(name)) => relative_to(path, &format!("src/bin/{name}.rs")),
                (None, None) => None,
            };
            if let Some(target) = target {
                let label = name.unwrap_or("binary");
                facts.entries.push(EntryPoint {
                    path: target,
                    evidence: clip(&format!("Cargo.toml [[bin]] {label}"), EVIDENCE_LIMIT),
                });
            }
        }
    }
    facts
}

fn npm_facts(path: &RelativePath, bytes: Option<&[u8]>, names: &BTreeSet<&RelativePath>) -> Facts {
    let mut facts = Facts::default();
    let Some(value) =
        bytes.and_then(|bytes| serde_json::from_slice::<serde_json::Value>(bytes).ok())
    else {
        return facts;
    };
    facts.workspace_root = value.get("workspaces").is_some();
    let manager = if sibling(names, path, "yarn.lock") {
        "yarn"
    } else if sibling(names, path, "pnpm-lock.yaml") {
        "pnpm"
    } else {
        "npm"
    };
    let scripts = value.get("scripts").and_then(serde_json::Value::as_object);
    if let Some(script) =
        scripts.and_then(|scripts| scripts.get("test")).and_then(serde_json::Value::as_str)
        && !script.contains("no test specified")
    {
        facts.test.push(command(
            &[manager, "test"],
            path,
            format!("package.json scripts.test = {script}"),
        ));
    }
    if let Some(script) =
        scripts.and_then(|scripts| scripts.get("build")).and_then(serde_json::Value::as_str)
    {
        let argv: &[&str] =
            if manager == "yarn" { &["yarn", "build"] } else { &[manager, "run", "build"] };
        facts.build.push(command(argv, path, format!("package.json scripts.build = {script}")));
    }
    let mut targets: Vec<(String, &str)> = Vec::new();
    if let Some(main) = value.get("main").and_then(serde_json::Value::as_str) {
        targets.push((main.to_owned(), "package.json main"));
    }
    match value.get("bin") {
        Some(serde_json::Value::String(bin)) => targets.push((bin.clone(), "package.json bin")),
        Some(serde_json::Value::Object(bins)) => {
            for bin in bins.values().filter_map(serde_json::Value::as_str) {
                targets.push((bin.to_owned(), "package.json bin"));
            }
        }
        _ => {}
    }
    for (target, evidence) in targets {
        if let Some(entry) = relative_to(path, &target) {
            facts.entries.push(EntryPoint { path: entry, evidence: evidence.to_owned() });
        }
    }
    facts
}

fn python_facts(
    path: &RelativePath,
    bytes: Option<&[u8]>,
    file_name: &str,
) -> (Facts, Option<String>) {
    let mut facts = Facts::default();
    let text = text_of(bytes);
    let mut pytest = None;
    match file_name {
        "pytest.ini" => pytest = Some("pytest.ini is present".to_owned()),
        "tox.ini" if text.is_some_and(|text| text.contains("[pytest]")) => {
            pytest = Some("tox.ini has a [pytest] section".to_owned());
        }
        "setup.cfg" if text.is_some_and(|text| text.contains("[tool:pytest]")) => {
            pytest = Some("setup.cfg has a [tool:pytest] section".to_owned());
        }
        "pyproject.toml" => {
            if let Some(table) = text.and_then(|text| text.parse::<toml::Table>().ok()) {
                if table.get("tool").and_then(|tool| tool.get("pytest")).is_some() {
                    pytest = Some("pyproject.toml configures pytest".to_owned());
                }
                let scripts = table
                    .get("project")
                    .and_then(|project| project.get("scripts"))
                    .and_then(toml::Value::as_table);
                for (name, target) in scripts.into_iter().flatten() {
                    let module = target.as_str().and_then(|target| target.split(':').next());
                    if let Some(module) = module {
                        let file = format!("{}.py", module.trim().replace('.', "/"));
                        for candidate in [file.clone(), format!("src/{file}")] {
                            if let Some(entry) = relative_to(path, &candidate) {
                                facts.entries.push(EntryPoint {
                                    path: entry,
                                    evidence: clip(
                                        &format!("pyproject.toml project.scripts {name}"),
                                        EVIDENCE_LIMIT,
                                    ),
                                });
                            }
                        }
                    }
                }
            }
        }
        _ => {}
    }
    (facts, pytest)
}

fn go_facts(path: &RelativePath) -> Facts {
    let mut facts = Facts::default();
    facts.test.push(command(&["go", "test", "./..."], path, "go.mod is present"));
    facts.build.push(command(&["go", "build", "./..."], path, "go.mod is present"));
    facts
}

fn maven_facts(path: &RelativePath) -> Facts {
    let mut facts = Facts::default();
    facts.test.push(command(&["mvn", "test"], path, "pom.xml is present"));
    facts.build.push(command(&["mvn", "package"], path, "pom.xml is present"));
    facts
}

fn gradle_facts(path: &RelativePath, names: &BTreeSet<&RelativePath>) -> Facts {
    let mut facts = Facts::default();
    let wrapper = sibling(names, path, "gradlew");
    let tool = if wrapper { "./gradlew" } else { "gradle" };
    let evidence =
        if wrapper { "a Gradle build with a wrapper script" } else { "a Gradle build file" };
    facts.test.push(command(&[tool, "test"], path, evidence));
    facts.build.push(command(&[tool, "build"], path, evidence));
    facts
}

fn cmake_facts(path: &RelativePath, bytes: Option<&[u8]>) -> Facts {
    let mut facts = Facts::default();
    let lowered = text_of(bytes).map(str::to_ascii_lowercase);
    if lowered.is_some_and(|text| text.contains("enable_testing") || text.contains("add_test")) {
        facts.test.push(command(
            &["ctest"],
            path,
            "CMakeLists.txt enables testing; a configured build directory is required",
        ));
    }
    facts
}

fn make_targets(text: &str) -> BTreeSet<&str> {
    text.lines()
        .filter(|line| !line.starts_with(['\t', ' ', '#', '.']))
        .filter_map(|line| {
            let (target, rest) = line.split_once(':')?;
            if rest.starts_with('=') || target.contains(['=', '$', '%', ' ']) {
                return None;
            }
            Some(target.trim())
        })
        .collect()
}

fn make_facts(path: &RelativePath, bytes: Option<&[u8]>) -> Facts {
    let mut facts = Facts::default();
    let Some(text) = text_of(bytes) else {
        return facts;
    };
    let targets = make_targets(text);
    for name in ["test", "check"] {
        if targets.contains(name) {
            facts.test.push(command(
                &["make", name],
                path,
                format!("the Makefile defines the target {name}"),
            ));
        }
    }
    if targets.contains("build") {
        facts.build.push(command(
            &["make", "build"],
            path,
            "the Makefile defines the target build",
        ));
    } else if targets.contains("all") {
        facts.build.push(command(&["make"], path, "the Makefile defines the target all"));
    }
    facts
}

fn has_extension(name: &str, extension: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(stem, found)| !stem.is_empty() && found == extension)
}

fn is_test_file_name(name: &str) -> bool {
    name.ends_with("_test.go")
        || name.ends_with("_test.py")
        || (name.starts_with("test_") && has_extension(name, "py"))
        || name.ends_with("_test.rs")
        || name.ends_with("Test.java")
        || name.ends_with("Tests.java")
        || name.contains(".test.")
        || name.contains(".spec.")
}

fn structural_entry(path: &RelativePath) -> Option<&'static str> {
    let components: Vec<&str> = path.components().collect();
    let name = path.file_name();
    let parent = components.len().checked_sub(2).map(|index| components[index]);
    let grandparent = components.len().checked_sub(3).map(|index| components[index]);
    match name {
        "main.rs" if parent == Some("src") => Some("a Rust binary crate root"),
        "main.rs" if grandparent == Some("bin") => Some("a Rust binary in src/bin"),
        "main.go" => Some("a Go file named main.go"),
        "__main__.py" => Some("a Python module that runs with python -m"),
        "main.py" => Some("a Python file named main.py"),
        "main.c" => Some("a C file named main.c"),
        _ if parent == Some("bin") && grandparent == Some("src") && has_extension(name, "rs") => {
            Some("a Rust binary in src/bin")
        }
        _ => None,
    }
}

fn is_ci_file(path: &RelativePath) -> bool {
    let name = path.file_name();
    let text = path.as_str();
    CI_NAMES.contains(&name)
        || text == ".circleci/config.yml"
        || (text.starts_with(".github/workflows/")
            && (has_extension(name, "yml") || has_extension(name, "yaml")))
}

pub fn is_test_path(path: &RelativePath) -> bool {
    let components: Vec<&str> = path.components().collect();
    let last = components.len().saturating_sub(1);
    components[..last].iter().any(|part| TEST_DIRECTORIES.contains(part))
        || is_test_file_name(path.file_name())
}

pub fn is_ci_path(path: &RelativePath) -> bool {
    is_ci_file(path)
}

fn classify_tests(files: &[SourceFile]) -> Vec<TestLocation> {
    let mut directories: BTreeMap<RelativePath, usize> = BTreeMap::new();
    let mut named: BTreeMap<RelativePath, usize> = BTreeMap::new();
    for file in files {
        let components: Vec<&str> = file.path.components().collect();
        let last = components.len() - 1;
        let marker = components[..last].iter().position(|part| TEST_DIRECTORIES.contains(part));
        if let Some(index) = marker {
            let joined = components[..=index].join("/");
            if let Ok(directory) = RelativePath::parse(&joined) {
                *directories.entry(directory).or_default() += 1;
            }
            continue;
        }
        if is_test_file_name(file.path.file_name()) {
            let place = file.path.parent().unwrap_or_else(|| file.path.clone());
            *named.entry(place).or_default() += 1;
        }
    }
    let mut locations: Vec<TestLocation> = directories
        .into_iter()
        .map(|(path, files)| TestLocation { path, files, reason: "directory name" })
        .collect();
    locations.extend(named.into_iter().map(|(path, files)| TestLocation {
        path,
        files,
        reason: "file name pattern",
    }));
    locations.sort_by(|left, right| left.path.cmp(&right.path));
    locations
}

fn limit<T>(mut items: Vec<T>, options: &DiscoveryOptions, truncated: &mut bool) -> Vec<T> {
    if items.len() > options.max_items {
        items.truncate(options.max_items);
        *truncated = true;
    }
    items
}

struct Scan {
    shares: BTreeMap<Language, (usize, Option<u64>)>,
    entries: BTreeMap<RelativePath, String>,
    manifests: Vec<Manifest>,
    lockfiles: Vec<RelativePath>,
    ci_files: Vec<RelativePath>,
}

fn scan(files: &[SourceFile]) -> Scan {
    let mut scan = Scan {
        shares: BTreeMap::new(),
        entries: BTreeMap::new(),
        manifests: Vec::new(),
        lockfiles: Vec::new(),
        ci_files: Vec::new(),
    };
    for file in files {
        let name = file.path.file_name();
        if let Some(language) = Language::from_path(&file.path) {
            let share = scan.shares.entry(language).or_insert((0, Some(0)));
            share.0 += 1;
            share.1 = share.1.zip(file.size).map(|(total, size)| total.saturating_add(size));
        }
        if let Some((_, system)) = MANIFESTS.iter().find(|(manifest, _)| *manifest == name) {
            scan.manifests.push(Manifest { path: file.path.clone(), system });
        }
        if LOCKFILES.contains(&name) {
            scan.lockfiles.push(file.path.clone());
        }
        if is_ci_file(&file.path) {
            scan.ci_files.push(file.path.clone());
        }
        if let Some(evidence) = structural_entry(&file.path) {
            scan.entries.entry(file.path.clone()).or_insert_with(|| evidence.to_owned());
        }
    }
    scan.manifests.sort_by(|left, right| left.path.cmp(&right.path));
    scan
}

fn inside_any(directory: Option<&RelativePath>, roots: &[Option<RelativePath>]) -> bool {
    roots.iter().any(|root| match (directory, root) {
        (Some(_), None) => true,
        (Some(directory), Some(root)) => directory != root && directory.starts_with(root),
        (None, _) => false,
    })
}

#[derive(Default)]
struct Collected {
    build: Vec<CommandCandidate>,
    test: Vec<CommandCandidate>,
    pytest: BTreeMap<Option<RelativePath>, (RelativePath, String)>,
    python_dirs: BTreeSet<Option<RelativePath>>,
}

fn collect(
    scan: &mut Scan,
    names: &BTreeSet<&RelativePath>,
    read: Reader<'_>,
    options: &DiscoveryOptions,
) -> Collected {
    let mut collected = Collected::default();
    let mut workspace_roots: BTreeMap<&'static str, Vec<Option<RelativePath>>> = BTreeMap::new();
    for manifest in scan.manifests.iter().take(options.max_manifests) {
        let name = manifest.path.file_name();
        let bytes = read(&manifest.path, options.max_manifest_bytes);
        let bytes = bytes.as_deref();
        let directory = manifest.path.parent();
        let nested = workspace_roots
            .get(manifest.system)
            .is_some_and(|roots| inside_any(directory.as_ref(), roots));
        let facts = match (manifest.system, name) {
            ("cargo", _) => cargo_facts(&manifest.path, bytes),
            ("npm", _) => npm_facts(&manifest.path, bytes, names),
            ("python", _) => {
                collected.python_dirs.insert(directory.clone());
                let (facts, found) = python_facts(&manifest.path, bytes, name);
                if let Some(evidence) = found {
                    collected
                        .pytest
                        .entry(directory.clone())
                        .or_insert((manifest.path.clone(), evidence));
                }
                facts
            }
            ("go", "go.mod") => go_facts(&manifest.path),
            ("maven", _) => maven_facts(&manifest.path),
            ("gradle", "build.gradle" | "build.gradle.kts") => gradle_facts(&manifest.path, names),
            ("cmake", _) => cmake_facts(&manifest.path, bytes),
            ("make", _) => make_facts(&manifest.path, bytes),
            _ => Facts::default(),
        };
        if facts.workspace_root {
            workspace_roots.entry(manifest.system).or_default().push(directory);
        }
        for entry in facts.entries {
            scan.entries.entry(entry.path).or_insert(entry.evidence);
        }
        if !nested {
            collected.test.extend(facts.test);
            collected.build.extend(facts.build);
        }
    }
    collected
}

fn python_runner_commands(files: &[SourceFile], scan: &Scan, collected: &mut Collected) {
    let has_python_tests = files.iter().any(|file| {
        let name = file.path.file_name();
        (name.starts_with("test_") || name.ends_with("_test.py")) && has_extension(name, "py")
    });
    for directory in &collected.python_dirs.clone() {
        if let Some((source, evidence)) = collected.pytest.get(directory) {
            collected.test.push(command(&["python", "-m", "pytest"], source, evidence));
        } else if has_python_tests
            && let Some(manifest) = scan.manifests.iter().find(|manifest| {
                manifest.system == "python" && manifest.path.parent() == *directory
            })
        {
            collected.test.push(command(
                &["python", "-m", "unittest", "discover"],
                &manifest.path,
                "test_*.py files exist and no pytest configuration was found",
            ));
        }
    }
}

fn finish_commands(
    commands: Vec<CommandCandidate>,
    options: &DiscoveryOptions,
    truncated: &mut bool,
) -> Vec<CommandCandidate> {
    let mut commands = commands;
    commands.sort_by(|left, right| {
        left.source.cmp(&right.source).then_with(|| left.argv.cmp(&right.argv))
    });
    commands.dedup_by(|left, right| left.argv == right.argv && left.directory == right.directory);
    limit(commands, options, truncated)
}

pub fn discover_files(
    files: &[SourceFile],
    read: Reader<'_>,
    options: &DiscoveryOptions,
) -> Discovery {
    let names: BTreeSet<&RelativePath> = files.iter().map(|file| &file.path).collect();
    let mut scan = scan(files);
    let mut collected = collect(&mut scan, &names, read, options);
    python_runner_commands(files, &scan, &mut collected);
    let mut truncated = false;
    let mut languages: Vec<LanguageShare> = scan
        .shares
        .iter()
        .map(|(language, (files, bytes))| LanguageShare {
            language: *language,
            files: *files,
            bytes: *bytes,
        })
        .collect();
    languages.sort_by(|left, right| {
        right.files.cmp(&left.files).then_with(|| left.language.cmp(&right.language))
    });
    scan.lockfiles.sort();
    scan.ci_files.sort();
    let entry_points =
        scan.entries.into_iter().map(|(path, evidence)| EntryPoint { path, evidence }).collect();
    Discovery {
        languages,
        manifests: limit(scan.manifests, options, &mut truncated),
        lockfiles: limit(scan.lockfiles, options, &mut truncated),
        test_locations: limit(classify_tests(files), options, &mut truncated),
        entry_points: limit(entry_points, options, &mut truncated),
        build_commands: finish_commands(collected.build, options, &mut truncated),
        test_commands: finish_commands(collected.test, options, &mut truncated),
        ci_files: limit(scan.ci_files, options, &mut truncated),
        files_seen: files.len(),
        truncated,
    }
}

pub fn discover_worktree(
    root: &WorkspaceRoot,
    options: &DiscoveryOptions,
) -> Result<Discovery, RootError> {
    let walk = root.walk_skipping(
        None,
        WalkLimits { max_entries: options.max_files, max_depth: 32 },
        &|name| name == ".git" || name == "node_modules",
    )?;
    let files: Vec<SourceFile> = walk
        .entries
        .iter()
        .filter(|entry| entry.metadata.kind == EntryKind::File)
        .map(|entry| SourceFile { path: entry.path.clone(), size: Some(entry.metadata.size) })
        .collect();
    let reader = |path: &RelativePath, limit: u64| root.read_file(path, limit).ok();
    let mut discovery = discover_files(&files, &reader, options);
    discovery.truncated |= walk.truncated;
    Ok(discovery)
}

impl Repository {
    pub fn discover_tree(
        &self,
        tree: &ObjectId,
        options: &DiscoveryOptions,
    ) -> Result<Discovery, GitError> {
        let listing = self.list_tree(tree, None, options.max_files)?;
        let mut blobs: BTreeMap<RelativePath, ObjectId> = BTreeMap::new();
        let mut files: Vec<SourceFile> = Vec::new();
        for file in listing.files {
            if matches!(file.entry_type(), EntryType::File { .. }) {
                files.push(SourceFile { path: file.path.clone(), size: None });
                blobs.insert(file.path, file.id);
            }
        }
        let reader = |path: &RelativePath, limit: u64| {
            let id = blobs.get(path)?;
            self.blob(id, limit).ok().map(|object| object.data.clone())
        };
        let mut discovery = discover_files(&files, &reader, options);
        discovery.truncated |= listing.truncated;
        Ok(discovery)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Discovery, DiscoveryOptions, SourceFile, discover_files, discover_worktree, is_ci_path,
        is_test_path, make_targets,
    };
    use crate::git::testkit::{FILE_MODE, Fixture};
    use crate::language::Language;
    use crate::path::RelativePath;
    use crate::root::{WorkspaceRoot, WriteMode};

    fn rel(text: &str) -> RelativePath {
        RelativePath::parse(text).unwrap()
    }

    #[test]
    fn test_and_ci_paths_are_recognized_by_directory_and_by_name() {
        for yes in [
            "tests/a.rs",
            "pkg/test/helper.py",
            "web/__tests__/x.js",
            "src/store_test.go",
            "pkg/test_cache.py",
            "src/Cache.spec.ts",
            "src/CacheTest.java",
        ] {
            assert!(is_test_path(&rel(yes)), "{yes}");
        }
        for no in ["src/main.rs", "src/testing.rs", "latest/a.py", "docs/spec.md"] {
            assert!(!is_test_path(&rel(no)), "{no}");
        }
        assert!(is_ci_path(&rel(".github/workflows/ci.yml")));
        assert!(is_ci_path(&rel("Jenkinsfile")));
        assert!(!is_ci_path(&rel("src/ci.rs")));
    }

    fn sample() -> Vec<(&'static str, &'static str)> {
        vec![
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/a\"]\n"),
            ("Cargo.lock", ""),
            (
                "crates/a/Cargo.toml",
                "[package]\nname = \"a\"\n[[bin]]\nname = \"tool\"\npath = \"src/tool.rs\"\n",
            ),
            ("crates/a/src/main.rs", "fn main() {}\n"),
            ("crates/a/src/lib.rs", ""),
            ("crates/a/tests/it.rs", ""),
            (
                "web/package.json",
                "{\"scripts\":{\"test\":\"vitest\",\"build\":\"vite build\"},\"main\":\"./dist/index.js\",\"bin\":{\"x\":\"cli.js\"}}",
            ),
            ("web/pnpm-lock.yaml", ""),
            ("web/src/app.ts", ""),
            ("web/src/app.test.ts", ""),
            ("svc/go.mod", "module example.com/svc\n"),
            ("svc/cmd/svc/main.go", "package main\n"),
            ("svc/svc_test.go", ""),
            (
                "py/pyproject.toml",
                "[project]\nname = \"p\"\n[project.scripts]\ntool = \"pkg.cli:main\"\n[tool.pytest.ini_options]\naddopts = \"-q\"\n",
            ),
            ("py/pkg/cli.py", ""),
            ("py/tests/test_x.py", ""),
            ("Makefile", "all: build\nbuild:\n\tcc x.c\ntest:\n\t./run\nVAR := 1\n"),
            (".github/workflows/ci.yml", ""),
        ]
    }

    fn run(files: &[(&str, &str)]) -> Discovery {
        let list: Vec<SourceFile> = files
            .iter()
            .map(|(path, content)| SourceFile { path: rel(path), size: Some(content.len() as u64) })
            .collect();
        let reader = |path: &RelativePath, limit: u64| {
            files
                .iter()
                .find(|(candidate, _)| *candidate == path.as_str())
                .filter(|(_, content)| content.len() as u64 <= limit)
                .map(|(_, content)| content.as_bytes().to_vec())
        };
        discover_files(&list, &reader, &DiscoveryOptions::default())
    }

    #[test]
    fn a_polyglot_repository_is_described_from_its_structure() {
        let found = run(&sample());
        let systems: Vec<_> = found.manifests.iter().map(|manifest| manifest.system).collect();
        assert!(systems.contains(&"cargo") && systems.contains(&"npm") && systems.contains(&"go"));
        assert_eq!(found.lockfiles.len(), 2);
        assert_eq!(found.ci_files, vec![rel(".github/workflows/ci.yml")]);
        let rust = found.languages.iter().find(|share| share.language == Language::Rust).unwrap();
        assert_eq!(rust.files, 3);
        let tests: Vec<_> =
            found.test_locations.iter().map(|location| location.path.as_str()).collect();
        assert_eq!(tests, vec!["crates/a/tests", "py/tests", "svc", "web/src"]);
        let entries: Vec<_> = found.entry_points.iter().map(|entry| entry.path.as_str()).collect();
        for expected in [
            "crates/a/src/main.rs",
            "crates/a/src/tool.rs",
            "web/dist/index.js",
            "web/cli.js",
            "svc/cmd/svc/main.go",
            "py/pkg/cli.py",
        ] {
            assert!(entries.contains(&expected), "{expected} in {entries:?}");
        }
    }

    #[test]
    fn commands_come_from_manifests_with_their_evidence_and_directory() {
        let found = run(&sample());
        let tests: Vec<(String, Option<String>)> = found
            .test_commands
            .iter()
            .map(|candidate| {
                (candidate.argv.join(" "), candidate.directory.as_ref().map(ToString::to_string))
            })
            .collect();
        for expected in [
            ("cargo test --workspace", None),
            ("pnpm test", Some("web")),
            ("go test ./...", Some("svc")),
            ("python -m pytest", Some("py")),
            ("make test", None),
        ] {
            let wanted = (expected.0.to_owned(), expected.1.map(str::to_owned));
            assert!(tests.contains(&wanted), "{wanted:?} in {tests:?}");
        }
        assert!(
            !tests.iter().any(|(argv, directory)| argv == "cargo test"
                && directory.as_deref() == Some("crates/a"))
        );
        let builds: Vec<String> =
            found.build_commands.iter().map(|candidate| candidate.argv.join(" ")).collect();
        assert!(builds.contains(&"cargo build --workspace".to_owned()));
        assert!(builds.contains(&"pnpm run build".to_owned()));
        assert!(builds.contains(&"make build".to_owned()));
        assert!(found.test_commands.iter().all(|candidate| !candidate.evidence.is_empty()));
    }

    #[test]
    fn unreadable_or_odd_manifests_give_no_command_and_no_failure() {
        let found = run(&[
            ("Cargo.toml", "this is = = not toml"),
            ("package.json", "{broken"),
            (
                "web/package.json",
                "{\"scripts\":{\"test\":\"echo \\\"Error: no test specified\\\" && exit 1\"}}",
            ),
            ("go.sum", ""),
            ("Makefile", "\u{1}\u{2}"),
        ]);
        assert_eq!(found.test_commands.len(), 0);
        assert_eq!(found.build_commands.len(), 0);
        assert_eq!(found.manifests.len(), 4);
    }

    #[test]
    fn make_targets_ignore_variables_rules_and_recipes() {
        let targets = make_targets(
            "VAR := 1\n.PHONY: test\ntest: deps\n\techo hi\n%.o: %.c\nall:\n# check:\nA=b: c\n",
        );
        assert!(targets.contains("test"));
        assert!(targets.contains("all"));
        assert!(!targets.contains("check"));
        assert!(!targets.contains("VAR"));
        assert_eq!(targets.len(), 2);
    }

    #[test]
    fn python_without_pytest_configuration_falls_back_to_the_standard_library_runner() {
        let found =
            run(&[("pyproject.toml", "[project]\nname = \"p\"\n"), ("tests/test_a.py", "")]);
        let commands: Vec<String> =
            found.test_commands.iter().map(|candidate| candidate.argv.join(" ")).collect();
        assert_eq!(commands, vec!["python -m unittest discover".to_owned()]);
    }

    #[test]
    fn lists_are_bounded_and_say_so() {
        let files: Vec<(String, &str)> =
            (0..30).map(|index| (format!("m{index}/go.mod"), "module x\n")).collect();
        let borrowed: Vec<(&str, &str)> =
            files.iter().map(|(path, content)| (path.as_str(), *content)).collect();
        let list: Vec<SourceFile> =
            borrowed.iter().map(|(path, _)| SourceFile { path: rel(path), size: None }).collect();
        let reader = |_: &RelativePath, _: u64| Some(b"module x\n".to_vec());
        let options = DiscoveryOptions { max_items: 5, ..DiscoveryOptions::default() };
        let found = discover_files(&list, &reader, &options);
        assert_eq!(found.manifests.len(), 5);
        assert_eq!(found.test_commands.len(), 5);
        assert!(found.truncated);
        let few = DiscoveryOptions { max_manifests: 2, ..DiscoveryOptions::default() };
        let found = discover_files(&list, &reader, &few);
        assert_eq!(found.test_commands.len(), 2);
    }

    #[test]
    fn a_working_directory_and_a_commit_give_the_same_answer() {
        let directory = tempfile::tempdir().unwrap();
        let root = WorkspaceRoot::open(directory.path()).unwrap();
        let files = sample();
        for (path, content) in &files {
            root.write_file(&rel(path), content.as_bytes(), false, WriteMode::CreateNew).unwrap();
        }
        std::fs::create_dir_all(directory.path().join("node_modules/dep")).unwrap();
        std::fs::write(directory.path().join("node_modules/dep/package.json"), "{}").unwrap();
        std::fs::create_dir_all(directory.path().join(".git")).unwrap();
        std::fs::write(directory.path().join(".git/Makefile"), "test:\n").unwrap();
        let from_directory = discover_worktree(&root, &DiscoveryOptions::default()).unwrap();
        let fixture = Fixture::new();
        let owned: Vec<(&str, &[u8], u32)> =
            files.iter().map(|(path, content)| (*path, content.as_bytes(), FILE_MODE)).collect();
        let tree = fixture.tree_from(&owned);
        let commit = fixture.commit_tree(tree, &[], "Alice", 1, "sample");
        let repository = fixture.open();
        let tree = repository.commit(&commit).unwrap().tree;
        let from_commit = repository.discover_tree(&tree, &DiscoveryOptions::default()).unwrap();
        assert_eq!(from_directory.manifests, from_commit.manifests);
        assert_eq!(from_directory.test_commands, from_commit.test_commands);
        assert_eq!(from_directory.entry_points, from_commit.entry_points);
        assert_eq!(from_directory.test_locations, from_commit.test_locations);
        assert!(from_directory.languages[0].bytes.is_some());
        assert!(from_commit.languages[0].bytes.is_none());
    }
}
