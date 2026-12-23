use serde::{Deserialize, Serialize};

use crate::features::{FeatureDef, FeatureSet, Kind, SPEC_ID, SPEC_VERSION};
use crate::{
    Feature, InputSpec, Manifest, ManifestProblem, Mode, ModelEntry, OutputSpec, Precision,
    SpecRef, Thresholds, Tier,
};

pub const SCHEMA_V2: u32 = 2;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputV2 {
    pub spec: String,
    pub spec_version: u32,
    #[serde(default)]
    pub interval_ms: Option<u64>,
    #[serde(default, rename = "features")]
    pub features: Vec<FeatureDef>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryV2 {
    pub id: String,
    pub tier: Tier,
    pub domain: String,
    pub file: String,
    pub sha256: String,
    pub architecture: String,
    #[serde(default)]
    pub precision: Precision,
    #[serde(default)]
    pub activations: Vec<crate::Activation>,
    pub license: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub mode: Mode,
    #[serde(default)]
    pub card: Option<String>,
    pub input: InputV2,
    #[serde(default)]
    pub outputs: Vec<OutputSpec>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestV2 {
    pub schema: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub card: Option<String>,
    #[serde(default, rename = "model")]
    pub models: Vec<EntryV2>,
}

impl ManifestV2 {
    pub fn parse(text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(text)
    }

    pub fn into_manifest(self) -> Result<Manifest, ManifestProblem> {
        let models =
            self.models.into_iter().map(EntryV2::into_entry).collect::<Result<Vec<_>, _>>()?;
        Ok(Manifest { schema: SCHEMA_V2, name: self.name, version: self.version, models })
    }
}

impl EntryV2 {
    fn into_entry(self) -> Result<ModelEntry, ManifestProblem> {
        let id = self.id.clone();
        if self.input.spec != SPEC_ID || self.input.spec_version != SPEC_VERSION {
            return Err(ManifestProblem::Spec {
                id,
                spec: self.input.spec,
                version: self.input.spec_version,
            });
        }
        let set = FeatureSet::new(self.input.features.clone())
            .map_err(|problem| ManifestProblem::Features { id: id.clone(), problem })?;
        let thresholds = self
            .outputs
            .iter()
            .find_map(|output| output.thresholds)
            .unwrap_or(Thresholds { warning: 1.0, critical: 1.0 });
        Ok(ModelEntry {
            id: self.id,
            tier: self.tier,
            domain: self.domain,
            file: self.file,
            sha256: self.sha256,
            architecture: self.architecture,
            activations: self.activations,
            license: self.license,
            source: self.source,
            input: projection(&self.input),
            thresholds,
            version: self.version,
            mode: self.mode,
            precision: self.precision,
            card: self.card,
            outputs: self.outputs,
            spec: Some(SpecRef { id: self.input.spec, version: self.input.spec_version }),
            features: Some(set),
        })
    }
}

fn projection(input: &InputV2) -> InputSpec {
    let window = input.features.iter().filter_map(|def| def.window.or(def.over)).max().unwrap_or(1);
    let features = input
        .features
        .iter()
        .filter(|def| def.kind != Kind::Calendar)
        .map(|def| Feature {
            series: def.series.clone(),
            labels: def.labels.clone(),
            mean: def.mean.unwrap_or(0.0),
            std: def.std.unwrap_or(1.0),
        })
        .collect();
    InputSpec { window, features, interval_ms: input.interval_ms }
}
