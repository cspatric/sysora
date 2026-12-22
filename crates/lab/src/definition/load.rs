use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::catalog::{EnvironmentsFile, WorkloadsFile};
use super::{Availability, Campaign, DefinitionError, Environment, FaultFile, Split, Workload};
use crate::util::valid_identifier;

pub const SCHEMA: u32 = 1;
const FILE_LIMIT: u64 = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BaselineStatus {
    Implemented,
    InterfaceOnly,
    NotBuilt,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Baseline {
    pub id: String,
    pub name: String,
    pub status: BaselineStatus,
    pub note: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Protocol {
    pub minimum_runs: u32,
    pub bootstrap_level: f64,
    pub resamples: u32,
    pub cost_threshold_percent: f64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BenchmarkFile {
    pub schema: u32,
    pub id: String,
    pub version: String,
    pub description: String,
    pub metrics: Vec<String>,
    pub protocol: Protocol,
    pub baseline: Vec<Baseline>,
}

#[derive(Clone, Debug)]
pub struct Benchmark {
    pub root: PathBuf,
    pub file: BenchmarkFile,
    pub environments: Vec<Environment>,
    pub workloads: Vec<Workload>,
    pub faults: BTreeMap<String, FaultFile>,
    pub campaigns: BTreeMap<String, Campaign>,
}

fn read_text(path: &Path) -> Result<String, DefinitionError> {
    let read = |source| DefinitionError::Read { path: path.to_path_buf(), source };
    let size = fs::metadata(path).map_err(read)?.len();
    if size > FILE_LIMIT {
        return Err(DefinitionError::TooLarge { path: path.to_path_buf(), limit: FILE_LIMIT });
    }
    fs::read_to_string(path).map_err(read)
}

fn parse<T: DeserializeOwned>(path: &Path) -> Result<T, DefinitionError> {
    toml::from_str(&read_text(path)?).map_err(|error| DefinitionError::Parse {
        path: path.to_path_buf(),
        message: error.to_string(),
    })
}

fn schema(path: &Path, found: u32) -> Result<(), DefinitionError> {
    if found == SCHEMA {
        Ok(())
    } else {
        Err(DefinitionError::Schema { path: path.to_path_buf(), found, supported: SCHEMA })
    }
}

fn toml_files(directory: &Path) -> Result<Vec<PathBuf>, DefinitionError> {
    let read = |source| DefinitionError::Read { path: directory.to_path_buf(), source };
    let mut files = Vec::new();
    for entry in fs::read_dir(directory).map_err(read)? {
        let path = entry.map_err(read)?.path();
        if path.extension().is_some_and(|extension| extension == "toml") {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

fn stem(path: &Path) -> &str {
    path.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default()
}

fn unique<'a>(kind: &str, ids: impl Iterator<Item = &'a str>) -> Result<(), DefinitionError> {
    let mut seen = BTreeSet::new();
    for id in ids {
        if !seen.insert(id) {
            return Err(DefinitionError::invalid(id, &format!("the {kind} id is used twice")));
        }
    }
    Ok(())
}

impl Benchmark {
    pub fn load(root: impl AsRef<Path>) -> Result<Self, DefinitionError> {
        let root = root.as_ref();
        let benchmark_path = root.join("benchmark.toml");
        let file: BenchmarkFile = parse(&benchmark_path)?;
        schema(&benchmark_path, file.schema)?;
        let environments_path = root.join("environments.toml");
        let environments: EnvironmentsFile = parse(&environments_path)?;
        schema(&environments_path, environments.schema)?;
        let workloads_path = root.join("workloads.toml");
        let workloads: WorkloadsFile = parse(&workloads_path)?;
        schema(&workloads_path, workloads.schema)?;
        let mut faults = BTreeMap::new();
        for path in toml_files(&root.join("faults"))? {
            let fault: FaultFile = parse(&path)?;
            schema(&path, fault.schema)?;
            if fault.id != stem(&path) {
                return Err(DefinitionError::invalid(&fault.id, "the file name is not the id"));
            }
            faults.insert(fault.id.clone(), fault);
        }
        let mut campaigns = BTreeMap::new();
        for path in toml_files(&root.join("campaigns"))? {
            let campaign: Campaign = parse(&path)?;
            schema(&path, campaign.schema)?;
            if campaign.id != stem(&path) {
                return Err(DefinitionError::invalid(&campaign.id, "the file name is not the id"));
            }
            campaigns.insert(campaign.id.clone(), campaign);
        }
        let benchmark = Self {
            root: root.to_path_buf(),
            file,
            environments: environments.environment,
            workloads: workloads.workload,
            faults,
            campaigns,
        };
        benchmark.validate()?;
        Ok(benchmark)
    }

    pub fn workload(&self, id: &str) -> Option<&Workload> {
        self.workloads.iter().find(|workload| workload.id == id)
    }

    pub fn environment(&self, id: &str) -> Option<&Environment> {
        self.environments.iter().find(|environment| environment.id == id)
    }

    pub fn split_of(&self, fault: &FaultFile) -> Split {
        fault
            .workloads
            .iter()
            .filter_map(|id| self.workload(id))
            .map(|workload| workload.split)
            .max()
            .unwrap_or(Split::Train)
    }

    pub fn validate(&self) -> Result<(), DefinitionError> {
        let file = &self.file;
        if !valid_identifier(&file.id) || file.version.trim().is_empty() {
            return Err(DefinitionError::invalid(&file.id, "the benchmark id or version is bad"));
        }
        let protocol = &file.protocol;
        if protocol.minimum_runs < 5
            || !(0.5..1.0).contains(&protocol.bootstrap_level)
            || protocol.resamples < 1000
            || protocol.cost_threshold_percent <= 0.0
        {
            return Err(DefinitionError::invalid(
                &file.id,
                "the statistical protocol is below the plan",
            ));
        }
        if file.metrics.is_empty() || file.baseline.is_empty() {
            return Err(DefinitionError::invalid(&file.id, "metrics and baselines are required"));
        }
        unique("baseline", file.baseline.iter().map(|b| b.id.as_str()))?;
        unique("workload", self.workloads.iter().map(|w| w.id.as_str()))?;
        unique("environment", self.environments.iter().map(|e| e.id.as_str()))?;
        unique("program", self.workloads.iter().map(|w| w.name.as_str()))?;
        self.workloads.iter().try_for_each(Workload::validate)?;
        self.environments.iter().try_for_each(Environment::validate)?;
        for fault in self.faults.values() {
            fault.validate()?;
            for id in &fault.workloads {
                let workload = self.workload(id).ok_or_else(|| {
                    DefinitionError::invalid(&fault.id, &format!("unknown workload {id}"))
                })?;
                if workload.status != Availability::RunsHere || workload.split != Split::Train {
                    return Err(DefinitionError::invalid(
                        &fault.id,
                        &format!("workload {id} is not a train workload that runs here"),
                    ));
                }
            }
        }
        for campaign in self.campaigns.values() {
            campaign.validate()?;
            if self.environment(&campaign.environment).is_none() {
                return Err(DefinitionError::invalid(&campaign.id, "unknown environment"));
            }
            let named = campaign.faults.iter().chain(
                campaign.mixed.iter().flat_map(|mixed| mixed.fault.iter().map(|f| &f.fault)),
            );
            for fault in named {
                if !self.faults.contains_key(fault) {
                    return Err(DefinitionError::invalid(
                        &campaign.id,
                        &format!("unknown fault {fault}"),
                    ));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::Benchmark;

    const BENCHMARK: &str = r#"
schema = 1
id = "bench"
version = "0.1.0"
description = "test"
metrics = ["recall"]
[protocol]
minimum_runs = 5
bootstrap_level = 0.95
resamples = 2000
cost_threshold_percent = 10.0
[[baseline]]
id = "b0"
name = "rules"
status = "implemented"
note = "n"
"#;

    const ENVIRONMENTS: &str = r#"
schema = 1
[[environment]]
id = "laptop"
description = "one laptop"
status = "runs-here"
[[environment]]
id = "cluster"
description = "a cluster"
status = "cannot-run-here"
reason = "no cluster"
"#;

    const WORKLOADS: &str = r#"
schema = 1
[[workload]]
id = "cpu-generator"
split = "train"
kind = "generator"
name = "cpu"
description = "busy loops"
status = "runs-here"
[[workload]]
id = "broker"
split = "test"
kind = "program"
name = "a message broker"
description = "sealed"
status = "cannot-run-here"
reason = "none installed"
"#;

    const FAULT: &str = r#"
schema = 1
id = "cpu-runaway"
description = "stressor"
mechanism = "cpu_saturation"
domains = ["cpu"]
workloads = ["cpu-generator"]
minimum_fault_seconds = 20
[tolerance]
before_seconds = 15
after_seconds = 120
[inject]
kind = "cpu-burn"
threads_per_cpu = 1
nice = 19
"#;

    const CAMPAIGN: &str = r#"
schema = 1
id = "short"
description = "d"
environment = "laptop"
interval_seconds = 1
lead_seconds = 75
fault_seconds = 40
tail_seconds = 35
runs_per_fault = 5
fault_free_runs = 5
faults = ["cpu-runaway"]
"#;

    fn write(root: &Path, relative: &str, text: &str) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn tree() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "benchmark.toml", BENCHMARK);
        write(dir.path(), "environments.toml", ENVIRONMENTS);
        write(dir.path(), "workloads.toml", WORKLOADS);
        write(dir.path(), "faults/cpu-runaway.toml", FAULT);
        write(dir.path(), "campaigns/short.toml", CAMPAIGN);
        dir
    }

    #[test]
    fn a_consistent_tree_loads() {
        let dir = tree();
        let benchmark = Benchmark::load(dir.path()).unwrap();
        assert_eq!(benchmark.faults.len(), 1);
        assert_eq!(benchmark.campaigns.len(), 1);
        let fault = &benchmark.faults["cpu-runaway"];
        assert_eq!(benchmark.split_of(fault).as_str(), "train");
    }

    #[test]
    fn the_file_name_must_be_the_id() {
        let dir = tree();
        fs::rename(
            dir.path().join("faults/cpu-runaway.toml"),
            dir.path().join("faults/other.toml"),
        )
        .unwrap();
        assert!(Benchmark::load(dir.path()).unwrap_err().to_string().contains("file name"));
    }

    #[test]
    fn a_fault_may_only_use_train_workloads_that_run_here() {
        let dir = tree();
        write(dir.path(), "faults/cpu-runaway.toml", &FAULT.replace("cpu-generator", "broker"));
        assert!(Benchmark::load(dir.path()).is_err());
        write(dir.path(), "faults/cpu-runaway.toml", &FAULT.replace("cpu-generator", "nobody"));
        assert!(Benchmark::load(dir.path()).unwrap_err().to_string().contains("unknown workload"));
    }

    #[test]
    fn a_campaign_cannot_name_what_does_not_exist() {
        let dir = tree();
        write(dir.path(), "campaigns/short.toml", &CAMPAIGN.replace("laptop", "moon"));
        assert!(Benchmark::load(dir.path()).is_err());
        write(
            dir.path(),
            "campaigns/short.toml",
            &CAMPAIGN.replace("[\"cpu-runaway\"]", "[\"ghost\"]"),
        );
        assert!(Benchmark::load(dir.path()).unwrap_err().to_string().contains("unknown fault"));
    }

    #[test]
    fn a_program_belongs_to_exactly_one_split() {
        let dir = tree();
        let twice = format!(
            "{WORKLOADS}[[workload]]\nid = \"cpu-again\"\nsplit = \"validation\"\nkind = \"generator\"\nname = \"cpu\"\ndescription = \"d\"\nstatus = \"runs-here\"\n"
        );
        write(dir.path(), "workloads.toml", &twice);
        assert!(Benchmark::load(dir.path()).unwrap_err().to_string().contains("used twice"));
    }

    #[test]
    fn the_protocol_cannot_be_weaker_than_the_plan() {
        let dir = tree();
        write(
            dir.path(),
            "benchmark.toml",
            &BENCHMARK.replace("minimum_runs = 5", "minimum_runs = 3"),
        );
        assert!(Benchmark::load(dir.path()).is_err());
    }

    #[test]
    fn a_wrong_schema_and_an_unknown_key_are_refused() {
        let dir = tree();
        write(dir.path(), "environments.toml", &ENVIRONMENTS.replace("schema = 1", "schema = 2"));
        assert!(Benchmark::load(dir.path()).unwrap_err().to_string().contains("schema"));
        write(dir.path(), "environments.toml", &format!("{ENVIRONMENTS}\nextra = 1"));
        assert!(Benchmark::load(dir.path()).is_err());
    }

    #[test]
    fn a_huge_file_is_refused_before_it_is_read() {
        let dir = tree();
        write(dir.path(), "faults/cpu-runaway.toml", &"#".repeat(1 << 21));
        assert!(Benchmark::load(dir.path()).unwrap_err().to_string().contains("larger"));
    }
}
