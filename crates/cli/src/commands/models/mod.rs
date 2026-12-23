use std::io::Write;

use sysora_agent::Config;
use sysora_models::{LoadSummary, Manifest, MemoryBudget, ModelPack, Tier, Verification};
use sysora_telemetry::count_as_f64;
use sysora_trust::{PackSignature, check_pack};

use crate::render::{self, Table};
use crate::{CliError, Outcome};

mod install;
mod pull;
#[cfg(feature = "sign")]
mod signing;

pub use install::InstallError;
pub(crate) use install::install;
pub(crate) use pull::pull;
#[cfg(feature = "sign")]
pub use signing::SignError;
#[cfg(feature = "sign")]
pub(crate) use signing::{keygen, sign};

fn open(config: &Config, out: &mut dyn Write) -> Result<Option<ModelPack>, CliError> {
    match ModelPack::open(&config.models.dir) {
        Ok(pack) => Ok(Some(pack)),
        Err(error) if error.is_missing() => {
            writeln!(out, "no model pack at {}", config.models.dir.display())?;
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn tier_name(tier: Tier) -> &'static str {
    match tier {
        Tier::Nano => "nano",
        Tier::Predictor => "predictor",
        Tier::Embedding => "embedding",
        Tier::Verifier => "verifier",
    }
}

pub(crate) fn list(config: &Config, out: &mut dyn Write) -> Result<Outcome, CliError> {
    let Some(pack) = open(config, out)? else {
        return Ok(Outcome::Success);
    };
    let report = pack.load_at(
        MemoryBudget::from_megabytes(config.models.memory_budget_mb),
        config.agent.interval,
    );
    write_listing(out, &pack, &report.summary())?;
    Ok(Outcome::Success)
}

fn write_listing(
    out: &mut dyn Write,
    pack: &ModelPack,
    summary: &LoadSummary,
) -> Result<(), CliError> {
    let manifest = pack.manifest();
    writeln!(out, "{} {} ({})", manifest.name, manifest.version, pack.root().display())?;
    write_models(out, manifest, summary)
}

fn write_models(
    out: &mut dyn Write,
    manifest: &Manifest,
    summary: &LoadSummary,
) -> Result<(), CliError> {
    let mut table = Table::new(&[
        "ID",
        "TIER",
        "DOMAIN",
        "ARCHITECTURE",
        "MODE",
        "VERSION",
        "PARAMETERS",
        "MEMORY",
        "STATE",
    ]);
    for loaded in &summary.loaded {
        table.row(vec![
            loaded.id.clone(),
            tier_name(loaded.tier).to_owned(),
            loaded.domain.clone(),
            loaded.architecture.clone(),
            loaded.mode.to_string(),
            loaded.version.clone().unwrap_or_default(),
            loaded.parameters.to_string(),
            render::bytes(count_as_f64(loaded.memory_bytes)),
            "loaded".to_owned(),
        ]);
    }
    for rejected in &summary.rejected {
        let entry = manifest.entry(&rejected.id);
        table.row(vec![
            rejected.id.clone(),
            entry.map_or_else(String::new, |entry| tier_name(entry.tier).to_owned()),
            entry.map_or_else(String::new, |entry| entry.domain.clone()),
            entry.map_or_else(String::new, |entry| entry.architecture.clone()),
            entry.map_or_else(String::new, |entry| entry.mode.to_string()),
            entry.and_then(|entry| entry.version.clone()).unwrap_or_default(),
            String::new(),
            String::new(),
            format!("rejected: {}", rejected.reason),
        ]);
    }
    if table.is_empty() {
        writeln!(out, "the pack lists no models")?;
    } else {
        table.write(out, 0)?;
        writeln!(
            out,
            "{} of {} in use",
            render::bytes(count_as_f64(summary.used_bytes)),
            render::bytes(count_as_f64(summary.budget_bytes))
        )?;
    }
    Ok(())
}

pub(crate) fn verify(config: &Config, out: &mut dyn Write) -> Result<Outcome, CliError> {
    let Some(pack) = open(config, out)? else {
        return Ok(Outcome::Failure);
    };
    let results = pack.verify();
    for result in &results {
        match &result.failure {
            None => writeln!(out, "ok       {}", result.id)?,
            Some(reason) => writeln!(out, "rejected {}: {reason}", result.id)?,
        }
    }
    if results.is_empty() {
        writeln!(out, "the pack lists no models")?;
    }
    let signature = signature_line(config, &pack, out)?;
    Ok(Outcome::from_success(signature && results.iter().all(Verification::is_verified)))
}

fn signature_line(
    config: &Config,
    pack: &ModelPack,
    out: &mut dyn Write,
) -> Result<bool, CliError> {
    let required = config.trust.require_signed_models;
    let keyring = config.trust.keyring()?;
    let outcome = check_pack(pack.root(), &keyring);
    match &outcome {
        PackSignature::Unsigned if !required => {}
        PackSignature::Unsigned => {
            writeln!(
                out,
                "signature missing: trust.require_signed_models is set and the pack has no manifest.toml.sig"
            )?;
        }
        PackSignature::Unchecked if required => {
            writeln!(
                out,
                "signature rejected: trust.require_signed_models is set and trust.keys lists no key"
            )?;
        }
        PackSignature::Unchecked => {
            writeln!(out, "signature present, not checked: trust.keys lists no key")?;
        }
        PackSignature::Valid(id) => writeln!(out, "signature ok       key {id}")?,
        PackSignature::Invalid(reason) => writeln!(out, "signature rejected: {reason}")?,
        PackSignature::Unreadable(reason) => writeln!(out, "signature rejected: {reason}")?,
    }
    Ok(outcome.is_acceptable(required))
}

#[cfg(test)]
mod tests {
    use sysora_agent::{Config, ModelsConfig};

    use super::{list, tier_name, verify};
    use crate::Outcome;
    use crate::testing::{write_paced_pack, write_pack};
    use sysora_models::Tier;

    fn config_for(dir: &std::path::Path) -> Config {
        Config {
            models: ModelsConfig {
                enabled: true,
                dir: dir.to_path_buf(),
                memory_budget_mb: 100,
                ..ModelsConfig::default()
            },
            ..Config::default()
        }
    }

    fn output(bytes: Vec<u8>) -> String {
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn a_missing_pack_is_reported_and_listing_still_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let config = config_for(&dir.path().join("absent"));
        let mut out = Vec::new();
        assert_eq!(list(&config, &mut out).unwrap(), Outcome::Success);
        assert!(output(out).starts_with("no model pack at "));
    }

    #[test]
    fn verifying_a_missing_pack_fails() {
        let dir = tempfile::tempdir().unwrap();
        let config = config_for(&dir.path().join("absent"));
        let mut out = Vec::new();
        assert_eq!(verify(&config, &mut out).unwrap(), Outcome::Failure);
    }

    #[test]
    fn listing_shows_each_loaded_model() {
        let dir = tempfile::tempdir().unwrap();
        write_pack(dir.path(), false);
        let mut out = Vec::new();
        assert_eq!(list(&config_for(dir.path()), &mut out).unwrap(), Outcome::Success);
        let text = output(out);
        assert!(text.contains("test-pack 0.0.1"), "{text}");
        assert!(text.contains("nano-memory"), "{text}");
        assert!(text.contains("nano"), "{text}");
        assert!(text.contains("memory"), "{text}");
        assert!(text.contains("loaded"), "{text}");
        assert!(text.contains(" in use"), "{text}");
    }

    #[test]
    fn listing_shows_the_architecture_mode_and_version_of_each_model() {
        let dir = tempfile::tempdir().unwrap();
        write_pack(dir.path(), false);
        let mut out = Vec::new();
        list(&config_for(dir.path()), &mut out).unwrap();
        let text = output(out);
        assert!(text.contains("ARCHITECTURE"), "{text}");
        assert!(text.contains("MODE"), "{text}");
        assert!(text.contains("mlp"), "{text}");
        assert!(text.contains("active"), "{text}");
        assert!(!text.contains("shadow"), "{text}");

        let fixture =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ml/tests/fixtures/pack2");
        let mut config = config_for(&fixture);
        config.agent.interval = std::time::Duration::from_secs(1);
        let mut out = Vec::new();
        list(&config, &mut out).unwrap();
        let text = output(out);
        let shadow = text.lines().find(|line| line.starts_with("gru-shadow")).unwrap();
        assert!(
            shadow.contains("gru") && shadow.contains("shadow") && shadow.contains(" 2 "),
            "{shadow}"
        );
        let active = text.lines().find(|line| line.starts_with("tcn-active")).unwrap();
        assert!(active.contains("tcn") && active.contains("active"), "{active}");
    }

    #[test]
    fn listing_shows_why_a_model_was_rejected() {
        let dir = tempfile::tempdir().unwrap();
        write_pack(dir.path(), true);
        let mut out = Vec::new();
        list(&config_for(dir.path()), &mut out).unwrap();
        let text = output(out);
        assert!(text.contains("rejected: the digest does not match"), "{text}");
    }

    #[test]
    fn listing_shows_a_model_that_was_trained_for_another_interval_as_rejected() {
        let dir = tempfile::tempdir().unwrap();
        write_paced_pack(dir.path(), 1_000);
        let mut out = Vec::new();
        assert_eq!(list(&config_for(dir.path()), &mut out).unwrap(), Outcome::Success);
        let text = output(out);
        assert!(
            text.contains(
                "rejected: it was trained on readings 1000 ms apart but the agent samples every 10000 ms"
            ),
            "{text}"
        );
    }

    #[test]
    fn listing_loads_a_model_trained_for_the_interval_of_the_agent() {
        let dir = tempfile::tempdir().unwrap();
        write_paced_pack(dir.path(), 10_000);
        let mut out = Vec::new();
        list(&config_for(dir.path()), &mut out).unwrap();
        let text = output(out);
        assert!(text.contains("loaded"), "{text}");
        assert!(!text.contains("rejected"), "{text}");
    }

    #[test]
    fn verification_does_not_judge_the_interval() {
        let dir = tempfile::tempdir().unwrap();
        write_paced_pack(dir.path(), 1_000);
        let mut out = Vec::new();
        assert_eq!(verify(&config_for(dir.path()), &mut out).unwrap(), Outcome::Success);
    }

    #[test]
    fn verification_passes_for_an_intact_pack() {
        let dir = tempfile::tempdir().unwrap();
        write_pack(dir.path(), false);
        let mut out = Vec::new();
        assert_eq!(verify(&config_for(dir.path()), &mut out).unwrap(), Outcome::Success);
        assert_eq!(output(out), "ok       nano-memory\n");
    }

    #[test]
    fn verification_fails_for_a_tampered_pack() {
        let dir = tempfile::tempdir().unwrap();
        write_pack(dir.path(), true);
        let mut out = Vec::new();
        assert_eq!(verify(&config_for(dir.path()), &mut out).unwrap(), Outcome::Failure);
        assert!(output(out).starts_with("rejected nano-memory: the digest does not match"));
    }

    #[test]
    fn a_broken_manifest_is_an_error_not_an_empty_listing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("manifest.toml"), "schema = [").unwrap();
        let mut out = Vec::new();
        assert!(list(&config_for(dir.path()), &mut out).is_err());
    }

    #[test]
    fn tier_names_are_lowercase() {
        assert_eq!(tier_name(Tier::Nano), "nano");
        assert_eq!(tier_name(Tier::Predictor), "predictor");
        assert_eq!(tier_name(Tier::Embedding), "embedding");
        assert_eq!(tier_name(Tier::Verifier), "verifier");
    }
}
