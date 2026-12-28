use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use rustix::fs::OFlags;
use rustix::io::Errno;
use rustix::process::geteuid;
use sysora_tool::{MAX_PATH_BYTES, check_path};
use thiserror::Error;

const GROUP_AND_OTHERS_WRITE: u32 = 0o022;

#[derive(Debug, Error)]
pub enum TrustError {
    #[error(
        "the policy path has to be absolute and in normal form, without `.`, `..` or empty parts"
    )]
    Path,
    #[error("no policy file at {}", .0.display())]
    Missing(PathBuf),
    #[error("{} is a symbolic link, the policy and the directories above it cannot be", .0.display())]
    Symlink(PathBuf),
    #[error("{} is not a directory", .0.display())]
    NotDirectory(PathBuf),
    #[error("{} is not a regular file", .0.display())]
    NotRegular(PathBuf),
    #[error("{} belongs to user {owner}, which is not trusted to own it", .path.display())]
    Owner { path: PathBuf, owner: u32 },
    #[error("{} can be written by its group or by others, its mode is {mode:03o}", .path.display())]
    Writable { path: PathBuf, mode: u32 },
    #[error("the policy file is larger than {limit} bytes")]
    TooLarge { limit: u64 },
    #[error("cannot read {}", .path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Owners {
    Root,
    RootOrCurrentUser,
}

#[derive(Clone, Debug)]
pub struct Trust {
    owners: Owners,
    anchor: PathBuf,
}

impl Trust {
    pub fn root_only() -> Self {
        Self { owners: Owners::Root, anchor: PathBuf::from("/") }
    }

    pub fn current_user_allowed() -> Self {
        Self { owners: Owners::RootOrCurrentUser, anchor: PathBuf::from("/") }
    }

    #[must_use]
    pub fn anchored_at(mut self, anchor: impl Into<PathBuf>) -> Self {
        self.anchor = anchor.into();
        self
    }

    pub fn owner_is_trusted(&self, owner: u32) -> bool {
        match self.owners {
            Owners::Root => owner == 0,
            Owners::RootOrCurrentUser => owner == 0 || owner == geteuid().as_raw(),
        }
    }

    pub fn allows_current_user(&self) -> bool {
        self.owners == Owners::RootOrCurrentUser
    }
}

fn normal_form(path: &Path) -> bool {
    path.to_str().is_some_and(|text| text.len() <= MAX_PATH_BYTES && check_path(text).is_ok())
}

fn check_directory(path: &Path, trust: &Trust) -> Result<(), TrustError> {
    let metadata = fs::symlink_metadata(path).map_err(|source| match source.kind() {
        io::ErrorKind::NotFound => TrustError::Missing(path.to_path_buf()),
        _ => TrustError::Read { path: path.to_path_buf(), source },
    })?;
    if metadata.file_type().is_symlink() {
        return Err(TrustError::Symlink(path.to_path_buf()));
    }
    if !metadata.is_dir() {
        return Err(TrustError::NotDirectory(path.to_path_buf()));
    }
    if !trust.owner_is_trusted(metadata.uid()) {
        return Err(TrustError::Owner { path: path.to_path_buf(), owner: metadata.uid() });
    }
    if metadata.mode() & GROUP_AND_OTHERS_WRITE != 0 {
        return Err(TrustError::Writable {
            path: path.to_path_buf(),
            mode: metadata.mode() & 0o7777,
        });
    }
    Ok(())
}

pub fn read_trusted(path: &Path, trust: &Trust, limit: u64) -> Result<Vec<u8>, TrustError> {
    if !normal_form(path) || path == Path::new("/") || !path.starts_with(&trust.anchor) {
        return Err(TrustError::Path);
    }
    let parent = path.parent().ok_or(TrustError::Path)?;
    let mut walked = PathBuf::from("/");
    if walked.starts_with(&trust.anchor) {
        check_directory(&walked, trust)?;
    }
    for component in parent.components().skip(1) {
        walked.push(component);
        if walked.starts_with(&trust.anchor) {
            check_directory(&walked, trust)?;
        }
    }
    open_and_read(path, trust, limit)
}

fn open_and_read(path: &Path, trust: &Trust, limit: u64) -> Result<Vec<u8>, TrustError> {
    let read_error = |source: io::Error| TrustError::Read { path: path.to_path_buf(), source };
    let nofollow = i32::try_from(OFlags::NOFOLLOW.bits()).unwrap_or(0);
    let file = match OpenOptions::new().read(true).custom_flags(nofollow).open(path) {
        Ok(file) => file,
        Err(source) if source.raw_os_error() == Some(Errno::LOOP.raw_os_error()) => {
            return Err(TrustError::Symlink(path.to_path_buf()));
        }
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            return Err(TrustError::Missing(path.to_path_buf()));
        }
        Err(source) => return Err(read_error(source)),
    };
    let metadata = file.metadata().map_err(read_error)?;
    if !metadata.file_type().is_file() {
        return Err(TrustError::NotRegular(path.to_path_buf()));
    }
    if !trust.owner_is_trusted(metadata.uid()) {
        return Err(TrustError::Owner { path: path.to_path_buf(), owner: metadata.uid() });
    }
    if metadata.mode() & GROUP_AND_OTHERS_WRITE != 0 {
        return Err(TrustError::Writable {
            path: path.to_path_buf(),
            mode: metadata.mode() & 0o7777,
        });
    }
    if metadata.len() > limit {
        return Err(TrustError::TooLarge { limit });
    }
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes).map_err(read_error)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limit {
        return Err(TrustError::TooLarge { limit });
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::{Path, PathBuf};

    use rustix::process::geteuid;

    use super::{Trust, TrustError, normal_form, read_trusted};

    const LIMIT: u64 = 1_024;

    struct Layout {
        _dir: tempfile::TempDir,
        base: PathBuf,
        file: PathBuf,
    }

    fn layout() -> Layout {
        let dir = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap().join("etc");
        fs::create_dir(&base).unwrap();
        fs::set_permissions(&base, fs::Permissions::from_mode(0o755)).unwrap();
        let file = base.join("policy.toml");
        fs::write(&file, b"version = 1\n").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
        Layout { _dir: dir, base, file }
    }

    fn trust(layout: &Layout) -> Trust {
        Trust::current_user_allowed().anchored_at(&layout.base)
    }

    #[test]
    fn a_file_that_nobody_else_can_write_is_read() {
        let layout = layout();
        assert_eq!(read_trusted(&layout.file, &trust(&layout), LIMIT).unwrap(), b"version = 1\n");
    }

    #[test]
    fn a_missing_file_is_reported_as_missing() {
        let layout = layout();
        let error =
            read_trusted(&layout.base.join("absent.toml"), &trust(&layout), LIMIT).unwrap_err();
        assert!(matches!(error, TrustError::Missing(_)));
        let nested = read_trusted(&layout.base.join("no/such/dir/p.toml"), &trust(&layout), LIMIT)
            .unwrap_err();
        assert!(matches!(nested, TrustError::Missing(_)));
    }

    #[test]
    fn a_file_writable_by_group_or_others_is_refused() {
        let layout = layout();
        for mode in [0o664, 0o666, 0o620, 0o602, 0o646] {
            fs::set_permissions(&layout.file, fs::Permissions::from_mode(mode)).unwrap();
            let error = read_trusted(&layout.file, &trust(&layout), LIMIT).unwrap_err();
            assert!(matches!(error, TrustError::Writable { .. }), "{mode:o}: {error}");
        }
        for mode in [0o600, 0o640, 0o644, 0o444, 0o400] {
            fs::set_permissions(&layout.file, fs::Permissions::from_mode(mode)).unwrap();
            assert!(read_trusted(&layout.file, &trust(&layout), LIMIT).is_ok(), "{mode:o}");
        }
    }

    #[test]
    fn a_directory_writable_by_group_or_others_is_refused() {
        let layout = layout();
        for mode in [0o775, 0o777, 0o757, 0o770 | 0o002] {
            fs::set_permissions(&layout.base, fs::Permissions::from_mode(mode)).unwrap();
            let error = read_trusted(&layout.file, &trust(&layout), LIMIT).unwrap_err();
            assert!(matches!(error, TrustError::Writable { .. }), "{mode:o}: {error}");
        }
    }

    #[test]
    fn only_directories_at_or_below_the_anchor_are_examined() {
        let layout = layout();
        let nested = layout.base.join("conf");
        fs::create_dir(&nested).unwrap();
        fs::set_permissions(&nested, fs::Permissions::from_mode(0o755)).unwrap();
        let file = nested.join("policy.toml");
        fs::write(&file, b"version = 1\n").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        fs::set_permissions(&layout.base, fs::Permissions::from_mode(0o777)).unwrap();
        let below = Trust::current_user_allowed().anchored_at(&nested);
        assert!(read_trusted(&file, &below, LIMIT).is_ok());
        let at = Trust::current_user_allowed().anchored_at(&layout.base);
        assert!(matches!(read_trusted(&file, &at, LIMIT), Err(TrustError::Writable { .. })));
    }

    #[test]
    fn a_symbolic_link_in_the_path_is_refused() {
        let layout = layout();
        let real = layout.base.join("real");
        fs::create_dir(&real).unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(real.join("policy.toml"), b"version = 1\n").unwrap();
        fs::set_permissions(real.join("policy.toml"), fs::Permissions::from_mode(0o644)).unwrap();
        symlink(&real, layout.base.join("linked")).unwrap();
        let through_directory = layout.base.join("linked/policy.toml");
        assert!(matches!(
            read_trusted(&through_directory, &trust(&layout), LIMIT),
            Err(TrustError::Symlink(_))
        ));
        symlink(real.join("policy.toml"), layout.base.join("alias.toml")).unwrap();
        assert!(matches!(
            read_trusted(&layout.base.join("alias.toml"), &trust(&layout), LIMIT),
            Err(TrustError::Symlink(_))
        ));
    }

    #[test]
    fn a_directory_is_not_a_policy() {
        let layout = layout();
        assert!(matches!(
            read_trusted(&layout.base, &trust(&layout), LIMIT),
            Err(TrustError::NotRegular(_))
        ));
    }

    #[test]
    fn the_owner_has_to_be_root_unless_the_current_user_is_allowed() {
        let layout = layout();
        let root_only = Trust::root_only().anchored_at(&layout.base);
        let result = read_trusted(&layout.file, &root_only, LIMIT);
        if geteuid().is_root() {
            assert!(result.is_ok());
        } else {
            assert!(matches!(result, Err(TrustError::Owner { .. })));
        }
        assert!(root_only.owner_is_trusted(0));
        assert!(!root_only.owner_is_trusted(geteuid().as_raw().saturating_add(1)));
        assert!(Trust::current_user_allowed().owner_is_trusted(geteuid().as_raw()));
        assert!(
            !Trust::current_user_allowed().owner_is_trusted(geteuid().as_raw().saturating_add(1))
        );
        assert!(Trust::current_user_allowed().allows_current_user());
        assert!(!root_only.allows_current_user());
    }

    #[test]
    fn the_size_limit_is_enforced() {
        let layout = layout();
        fs::write(&layout.file, vec![b'a'; 2_000]).unwrap();
        fs::set_permissions(&layout.file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(
            read_trusted(&layout.file, &trust(&layout), LIMIT),
            Err(TrustError::TooLarge { limit: LIMIT })
        ));
        assert_eq!(read_trusted(&layout.file, &trust(&layout), 2_000).unwrap().len(), 2_000);
        assert!(matches!(
            read_trusted(&layout.file, &trust(&layout), 1_999),
            Err(TrustError::TooLarge { .. })
        ));
    }

    #[test]
    fn paths_must_be_absolute_and_in_normal_form() {
        let layout = layout();
        let trust = trust(&layout);
        for text in [
            "policy.toml",
            "etc/policy.toml",
            "/etc/../etc/policy.toml",
            "/etc/./policy.toml",
            "/",
            "",
        ] {
            assert!(
                matches!(read_trusted(Path::new(text), &trust, LIMIT), Err(TrustError::Path)),
                "{text:?}"
            );
        }
        assert!(normal_form(Path::new("/etc/sysora/policy.toml")));
        assert!(!normal_form(Path::new("/etc//sysora")));
        assert!(!normal_form(Path::new("/etc/sysora/")));
    }

    #[test]
    fn a_file_outside_the_anchor_is_refused() {
        let layout = layout();
        let elsewhere = Trust::current_user_allowed().anchored_at(layout.base.join("sub"));
        assert!(matches!(read_trusted(&layout.file, &elsewhere, LIMIT), Err(TrustError::Path)));
    }
}
