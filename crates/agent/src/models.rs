use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysora_models::{LoadSummary, LoadedModel, MemoryBudget, ModelEntry, ModelPack};
use sysora_trust::{PackSignature, TrustSettings, check_pack};
use tracing::{info, warn};

use crate::ModelsConfig;

pub(crate) const MODEL_PREFIX: &str = "model:";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ModelsStatus {
    Disabled,
    Missing { dir: PathBuf },
    Invalid { dir: PathBuf, error: String },
    Loaded(LoadSummary),
}

impl ModelsStatus {
    pub fn loaded_count(&self) -> usize {
        match self {
            Self::Loaded(summary) => summary.loaded.len(),
            _ => 0,
        }
    }

    pub fn rejected_count(&self) -> usize {
        match self {
            Self::Loaded(summary) => summary.rejected.len(),
            _ => 0,
        }
    }

    pub fn used_bytes(&self) -> u64 {
        match self {
            Self::Loaded(summary) => u64::try_from(summary.used_bytes).unwrap_or(u64::MAX),
            _ => 0,
        }
    }

    pub(crate) fn unusable(&self) -> Option<String> {
        match self {
            Self::Missing { dir } => {
                Some(format!("the model pack at {} is missing", dir.display()))
            }
            Self::Invalid { dir, error } => {
                Some(format!("the model pack at {} cannot be used: {error}", dir.display()))
            }
            Self::Disabled | Self::Loaded(_) => None,
        }
    }
}

#[derive(Debug)]
pub(crate) struct ModelSet {
    pub(crate) status: ModelsStatus,
    pub(crate) loaded: Vec<LoadedModel>,
    pub(crate) entries: Vec<ModelEntry>,
}

impl ModelSet {
    fn without_models(status: ModelsStatus) -> Self {
        Self { status, loaded: Vec::new(), entries: Vec::new() }
    }
}

pub(crate) fn load(config: &ModelsConfig, interval: Duration, trust: &TrustSettings) -> ModelSet {
    if !config.enabled {
        info!("models are disabled, running with the statistical observers only");
        return ModelSet::without_models(ModelsStatus::Disabled);
    }
    let pack = match ModelPack::open(&config.dir) {
        Ok(pack) => pack,
        Err(error) if error.is_missing() => {
            info!(dir = %config.dir.display(), "no model pack found, running with the statistical observers only");
            return ModelSet::without_models(ModelsStatus::Missing { dir: config.dir.clone() });
        }
        Err(error) => {
            warn!(dir = %config.dir.display(), %error, "the model pack cannot be used");
            return ModelSet::without_models(ModelsStatus::Invalid {
                dir: config.dir.clone(),
                error: error.to_string(),
            });
        }
    };
    if let Some(error) = signature_problem(&config.dir, trust) {
        warn!(dir = %config.dir.display(), %error, "the model pack is not trusted");
        return ModelSet::without_models(ModelsStatus::Invalid { dir: config.dir.clone(), error });
    }
    let report = pack.load_at(MemoryBudget::from_megabytes(config.memory_budget_mb), interval);
    for rejected in &report.rejected {
        warn!(model = %rejected.id, reason = %rejected.reason, "a model was rejected");
    }
    info!(
        loaded = report.loaded.len(),
        rejected = report.rejected.len(),
        used_bytes = report.used_bytes,
        budget_bytes = report.budget_bytes,
        "models loaded"
    );
    let entries = report.loaded.iter().map(|model| model.entry.clone()).collect();
    ModelSet { status: ModelsStatus::Loaded(report.summary()), loaded: report.loaded, entries }
}

fn signature_problem(dir: &std::path::Path, trust: &TrustSettings) -> Option<String> {
    let keyring = match trust.keyring() {
        Ok(keyring) => keyring,
        Err(problem) => return Some(problem.to_string()),
    };
    let outcome = check_pack(dir, &keyring);
    if outcome.is_acceptable(trust.require_signed_models) {
        return None;
    }
    Some(match outcome {
        PackSignature::Unsigned => "trust.require_signed_models is set and the pack has no manifest.toml.sig".to_owned(),
        PackSignature::Unchecked => "trust.require_signed_models is set and trust.keys lists no key to check the signature with".to_owned(),
        PackSignature::Invalid(reason) => format!("the signature of the manifest is not valid: {reason}"),
        PackSignature::Unreadable(reason) => format!("the signature cannot be checked: {reason}"),
        PackSignature::Valid(_) => String::new(),
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::time::Duration;

    use sysora_models::{LoadSummary, RejectedModel, Rejection};

    use sysora_trust::TrustSettings;

    use super::{ModelsStatus, load};
    use crate::ModelsConfig;

    const INTERVAL: Duration = Duration::from_secs(10);

    fn config(dir: &Path) -> ModelsConfig {
        ModelsConfig {
            enabled: true,
            dir: dir.to_path_buf(),
            memory_budget_mb: 100,
            ..ModelsConfig::default()
        }
    }

    #[test]
    fn disabled_models_are_not_looked_for() {
        let config = ModelsConfig { enabled: false, ..ModelsConfig::default() };
        let set = load(&config, INTERVAL, &TrustSettings::default());
        assert_eq!(set.status, ModelsStatus::Disabled);
        assert!(set.loaded.is_empty());
    }

    #[test]
    fn a_missing_pack_is_reported_without_failing() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("nothing-here");
        let set = load(&config(&missing), INTERVAL, &TrustSettings::default());
        assert_eq!(set.status, ModelsStatus::Missing { dir: missing });
        assert!(set.loaded.is_empty());
    }

    #[test]
    fn a_broken_manifest_is_reported_as_invalid() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("manifest.toml"), "schema = [").unwrap();
        let set = load(&config(dir.path()), INTERVAL, &TrustSettings::default());
        match set.status {
            ModelsStatus::Invalid { dir: reported, error } => {
                assert_eq!(reported, dir.path());
                assert!(error.contains("manifest.toml"), "{error}");
            }
            other => panic!("unexpected status {other:?}"),
        }
    }

    #[test]
    fn an_empty_pack_loads_nothing_and_counts_zero() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("manifest.toml"),
            "schema = 1\nname = \"empty\"\nversion = \"0.0.1\"\n",
        )
        .unwrap();
        let set = load(&config(dir.path()), INTERVAL, &TrustSettings::default());
        assert_eq!(set.status.loaded_count(), 0);
        assert_eq!(set.status.rejected_count(), 0);
        assert!(matches!(set.status, ModelsStatus::Loaded(_)));
    }

    #[test]
    fn only_a_missing_or_invalid_pack_is_unusable() {
        assert_eq!(ModelsStatus::Disabled.unusable(), None);
        assert_eq!(ModelsStatus::Loaded(LoadSummary::default()).unusable(), None);
        let missing = ModelsStatus::Missing { dir: "/models".into() };
        assert_eq!(missing.unusable().as_deref(), Some("the model pack at /models is missing"));
        let invalid = ModelsStatus::Invalid { dir: "/models".into(), error: "bad".to_owned() };
        assert_eq!(
            invalid.unusable().as_deref(),
            Some("the model pack at /models cannot be used: bad")
        );
    }

    #[test]
    fn counts_come_from_the_load_summary() {
        let status = ModelsStatus::Loaded(LoadSummary {
            loaded: Vec::new(),
            rejected: vec![RejectedModel { id: "nano".to_owned(), reason: Rejection::Missing }],
            used_bytes: 0,
            budget_bytes: 10,
        });
        assert_eq!(status.rejected_count(), 1);
        assert_eq!(status.loaded_count(), 0);
        assert_eq!(ModelsStatus::Disabled.rejected_count(), 0);
        assert_eq!(ModelsStatus::Disabled.used_bytes(), 0);
        assert_eq!(status.used_bytes(), 0);
    }

    #[test]
    fn statuses_survive_a_json_round_trip() {
        let statuses = [
            ModelsStatus::Disabled,
            ModelsStatus::Missing { dir: "/usr/share/sysora/models".into() },
            ModelsStatus::Invalid { dir: "/models".into(), error: "bad".to_owned() },
            ModelsStatus::Loaded(LoadSummary::default()),
        ];
        for status in statuses {
            let text = serde_json::to_string(&status).unwrap();
            let parsed: ModelsStatus = serde_json::from_str(&text).unwrap();
            assert_eq!(parsed, status);
        }
    }

    const EMPTY_MANIFEST: &str = "schema = 1\nname = \"empty\"\nversion = \"0.0.1\"\n";

    fn signed_pack(signed: bool) -> (tempfile::TempDir, TrustSettings) {
        let key = sysora_trust::SigningKey::from_seed([9; 32]);
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("manifest.toml"), EMPTY_MANIFEST).unwrap();
        if signed {
            fs::write(dir.path().join("manifest.toml.sig"), key.sign(EMPTY_MANIFEST.as_bytes()))
                .unwrap();
        }
        let trust =
            TrustSettings { keys: vec![key.public().to_string()], require_signed_models: true };
        (dir, trust)
    }

    #[test]
    fn a_required_signature_lets_a_signed_pack_through() {
        let (dir, trust) = signed_pack(true);
        assert!(matches!(
            load(&config(dir.path()), INTERVAL, &trust).status,
            ModelsStatus::Loaded(_)
        ));
    }

    #[test]
    fn a_required_signature_refuses_an_unsigned_pack() {
        let (dir, trust) = signed_pack(false);
        let status = load(&config(dir.path()), INTERVAL, &trust).status;
        assert!(
            matches!(&status, ModelsStatus::Invalid { error, .. } if error.contains("no manifest.toml.sig")),
            "{status:?}"
        );
    }

    #[test]
    fn a_wrong_signature_is_refused_even_when_signatures_are_optional() {
        let (dir, mut trust) = signed_pack(true);
        trust.require_signed_models = false;
        fs::write(dir.path().join("manifest.toml"), format!("{EMPTY_MANIFEST}# edited\n")).unwrap();
        let status = load(&config(dir.path()), INTERVAL, &trust).status;
        assert!(
            matches!(&status, ModelsStatus::Invalid { error, .. } if error.contains("not valid")),
            "{status:?}"
        );
    }

    #[test]
    fn a_signature_by_an_unknown_key_blocks_the_pack_even_when_signatures_are_optional() {
        let (dir, _) = signed_pack(true);
        let status = load(&config(dir.path()), INTERVAL, &TrustSettings::default()).status;
        assert!(
            matches!(&status, ModelsStatus::Invalid { error, .. } if error.contains("does not match any of the")),
            "{status:?}"
        );
    }

    #[test]
    fn a_signature_by_a_key_added_to_trust_keys_is_accepted_without_requiring_signatures() {
        let (dir, mut trust) = signed_pack(true);
        trust.require_signed_models = false;
        let status = load(&config(dir.path()), INTERVAL, &trust).status;
        assert!(matches!(status, ModelsStatus::Loaded(_)), "{status:?}");
    }
}
