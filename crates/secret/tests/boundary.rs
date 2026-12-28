use std::fs;
use std::path::Path;

const READERS: [&str; 5] =
    ["secret", "provider-http", "provider-bedrock", "provider-gguf", "notify"];
const NEEDLES: [&str; 2] = [".expose_bytes(", ".expose_text("];

#[cfg(test)]
mod walk {
    use std::fs;
    use std::path::{Path, PathBuf};

    pub fn sources(root: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut pending = vec![root.to_path_buf()];
        while let Some(directory) = pending.pop() {
            for entry in fs::read_dir(&directory).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    pending.push(path);
                } else if path.extension().is_some_and(|extension| extension == "rs") {
                    found.push(path);
                }
            }
        }
        found.sort();
        found
    }
}

#[test]
fn only_the_reviewed_crates_read_secret_bytes() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut offenders = Vec::new();
    for entry in fs::read_dir(&crates).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if READERS.contains(&name.as_str()) || !entry.path().join("Cargo.toml").exists() {
            continue;
        }
        for path in walk::sources(&entry.path().join("src")) {
            let text = fs::read_to_string(&path).unwrap();
            for needle in NEEDLES {
                if text.contains(needle) {
                    offenders.push(format!("{} uses {needle}", path.display()));
                }
            }
        }
    }
    assert!(offenders.is_empty(), "crates that read secret bytes without review: {offenders:#?}");
}

#[test]
fn the_reviewed_list_names_crates_that_exist() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    for reader in READERS {
        let exists = crates.join(reader).join("Cargo.toml").exists();
        assert!(exists, "{reader}");
    }
}
