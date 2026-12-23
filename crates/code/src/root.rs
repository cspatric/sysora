use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rustix::fs::{
    AtFlags, CWD, Dir, FileType, Mode, OFlags, Stat, fchmod, fstat, linkat, mkdirat, openat,
    readlinkat, statat, symlinkat, unlinkat,
};
use rustix::io::Errno;
use thiserror::Error;

use crate::path::{PathError, RelativePath, is_plain_name};

static TEMPORARY_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Error)]
pub enum RootError {
    #[error("{path} passes through a symbolic link")]
    Symlink { path: String },
    #[error("{path} is not a directory")]
    NotDirectory { path: String },
    #[error("{path} does not exist")]
    NotFound { path: String },
    #[error("{path} already exists")]
    Exists { path: String },
    #[error("{path} is not a regular file")]
    NotRegular { path: String },
    #[error("{path} is larger than {limit} bytes")]
    TooLarge { path: String, limit: u64 },
    #[error("{name:?} is not a plain file name")]
    InvalidName { name: String },
    #[error("{path} cannot be reached: {source}")]
    Io {
        path: String,
        #[source]
        source: io::Error,
    },
    #[error(transparent)]
    Path(#[from] PathError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Directory,
    Symlink,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub kind: EntryKind,
    pub size: u64,
    pub mode: u32,
    pub modified_seconds: i64,
    pub modified_nanos: u32,
    pub inode: u64,
    pub device: u64,
    pub links: u64,
}

impl Metadata {
    fn from_stat(stat: &Stat) -> Self {
        Self {
            kind: kind_of(stat.st_mode),
            size: unsigned(stat.st_size),
            mode: stat.st_mode & 0o7777,
            modified_seconds: signed(stat.st_mtime),
            modified_nanos: u32::try_from(unsigned(stat.st_mtime_nsec)).unwrap_or(0),
            inode: unsigned(stat.st_ino),
            device: unsigned(stat.st_dev),
            links: unsigned(stat.st_nlink),
        }
    }

    pub fn is_executable(&self) -> bool {
        self.mode & 0o111 != 0
    }
}

fn unsigned<T: TryInto<u64>>(value: T) -> u64 {
    value.try_into().unwrap_or_default()
}

fn signed<T: TryInto<i64>>(value: T) -> i64 {
    value.try_into().unwrap_or_default()
}

fn kind_of(mode: u32) -> EntryKind {
    match FileType::from_raw_mode(mode) {
        FileType::RegularFile => EntryKind::File,
        FileType::Directory => EntryKind::Directory,
        FileType::Symlink => EntryKind::Symlink,
        _ => EntryKind::Other,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WalkLimits {
    pub max_entries: usize,
    pub max_depth: usize,
}

impl Default for WalkLimits {
    fn default() -> Self {
        Self { max_entries: 100_000, max_depth: 64 }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WalkEntry {
    pub path: RelativePath,
    pub metadata: Metadata,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Walk {
    pub entries: Vec<WalkEntry>,
    pub truncated: bool,
    pub skipped_names: usize,
    pub unreadable_directories: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteMode {
    CreateNew,
    Replace,
}

#[derive(Debug)]
pub struct WorkspaceRoot {
    directory: OwnedFd,
    path: PathBuf,
}

fn io_error(path: &str, errno: Errno) -> RootError {
    RootError::Io { path: path.to_owned(), source: io::Error::from(errno) }
}

fn classify(path: &str, errno: Errno, kind: Option<EntryKind>) -> RootError {
    match errno {
        Errno::NOENT => RootError::NotFound { path: path.to_owned() },
        Errno::EXIST => RootError::Exists { path: path.to_owned() },
        Errno::LOOP => RootError::Symlink { path: path.to_owned() },
        Errno::NOTDIR => match kind {
            Some(EntryKind::Symlink) => RootError::Symlink { path: path.to_owned() },
            _ => RootError::NotDirectory { path: path.to_owned() },
        },
        Errno::ISDIR => RootError::NotRegular { path: path.to_owned() },
        other => io_error(path, other),
    }
}

impl WorkspaceRoot {
    pub fn open(path: &Path) -> Result<Self, RootError> {
        let display = path.display().to_string();
        let canonical = std::fs::canonicalize(path)
            .map_err(|source| RootError::Io { path: display.clone(), source })?;
        let directory = openat(
            CWD,
            &canonical,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|errno| classify(&display, errno, None))?;
        Ok(Self { directory, path: canonical })
    }

    pub fn create(path: &Path) -> Result<Self, RootError> {
        let display = path.display().to_string();
        std::fs::create_dir(path).map_err(|source| match source.kind() {
            io::ErrorKind::AlreadyExists => RootError::Exists { path: display.clone() },
            _ => RootError::Io { path: display.clone(), source },
        })?;
        Self::open(path)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn try_clone(&self) -> Result<Self, RootError> {
        let directory = self
            .directory
            .try_clone()
            .map_err(|source| RootError::Io { path: self.path.display().to_string(), source })?;
        Ok(Self { directory, path: self.path.clone() })
    }

    pub fn sub_root(&self, components: &[&str]) -> Result<Self, RootError> {
        let descriptor = self.with_directory(components, false, |directory| {
            directory
                .try_clone_to_owned()
                .map_err(|source| RootError::Io { path: components.join("/"), source })
        })?;
        let mut path = self.path.clone();
        path.extend(components);
        Ok(Self { directory: descriptor, path })
    }

    pub fn metadata(&self, path: &RelativePath) -> Result<Option<Metadata>, RootError> {
        let components: Vec<&str> = path.components().collect();
        self.metadata_of(&components)
    }

    pub fn metadata_of(&self, components: &[&str]) -> Result<Option<Metadata>, RootError> {
        let display = components.join("/");
        let Some((leaf, parents)) = split_leaf(components)? else {
            return Ok(Some(self.root_metadata()?));
        };
        let outcome = self.with_directory(parents, false, |parent| {
            match statat(parent, leaf, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(stat) => Ok(Some(Metadata::from_stat(&stat))),
                Err(Errno::NOENT) => Ok(None),
                Err(errno) => Err(classify(&display, errno, None)),
            }
        });
        match outcome {
            Err(RootError::NotFound { .. }) => Ok(None),
            other => other,
        }
    }

    fn root_metadata(&self) -> Result<Metadata, RootError> {
        fstat(&self.directory)
            .map(|stat| Metadata::from_stat(&stat))
            .map_err(|errno| io_error(&self.path.display().to_string(), errno))
    }

    pub fn read_file(&self, path: &RelativePath, limit: u64) -> Result<Vec<u8>, RootError> {
        let components: Vec<&str> = path.components().collect();
        self.read_file_of(&components, limit)
    }

    pub fn read_file_of(&self, components: &[&str], limit: u64) -> Result<Vec<u8>, RootError> {
        let display = components.join("/");
        let mut file = self.open_file_of(components)?;
        let size = file
            .metadata()
            .map_err(|source| RootError::Io { path: display.clone(), source })?
            .len();
        if size > limit {
            return Err(RootError::TooLarge { path: display, limit });
        }
        let mut content = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
        let read = (&mut file)
            .take(limit.saturating_add(1))
            .read_to_end(&mut content)
            .map_err(|source| RootError::Io { path: display.clone(), source })?;
        if read as u64 > limit {
            return Err(RootError::TooLarge { path: display, limit });
        }
        Ok(content)
    }

    pub fn open_file(&self, path: &RelativePath) -> Result<File, RootError> {
        let components: Vec<&str> = path.components().collect();
        self.open_file_of(&components)
    }

    pub fn open_file_of(&self, components: &[&str]) -> Result<File, RootError> {
        let display = components.join("/");
        let Some((leaf, parents)) = split_leaf(components)? else {
            return Err(RootError::NotRegular { path: display });
        };
        let descriptor = self.with_directory(parents, false, |parent| {
            let descriptor = openat(
                parent,
                leaf,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|errno| classify(&display, errno, None))?;
            let stat = fstat(&descriptor).map_err(|errno| io_error(&display, errno))?;
            if kind_of(stat.st_mode) != EntryKind::File {
                return Err(RootError::NotRegular { path: display.clone() });
            }
            Ok(descriptor)
        })?;
        Ok(File::from(descriptor))
    }

    pub fn read_link(&self, path: &RelativePath) -> Result<String, RootError> {
        let components: Vec<&str> = path.components().collect();
        let display = path.to_string();
        let Some((leaf, parents)) = split_leaf(&components)? else {
            return Err(RootError::NotRegular { path: display });
        };
        self.with_directory(parents, false, |parent| {
            let target = readlinkat(parent, leaf, Vec::new())
                .map_err(|errno| classify(&display, errno, None))?;
            Ok(String::from_utf8_lossy(target.to_bytes()).into_owned())
        })
    }

    pub fn create_dir_all(&self, path: &RelativePath) -> Result<(), RootError> {
        let components: Vec<&str> = path.components().collect();
        self.with_directory(&components, true, |_| Ok(()))
    }

    pub fn write_file(
        &self,
        path: &RelativePath,
        content: &[u8],
        executable: bool,
        mode: WriteMode,
    ) -> Result<(), RootError> {
        let components: Vec<&str> = path.components().collect();
        let display = path.to_string();
        let Some((leaf, parents)) = split_leaf(&components)? else {
            return Err(RootError::NotRegular { path: display });
        };
        self.with_directory(parents, true, |parent| {
            write_in(parent, leaf, content, executable, mode, &display)
        })
    }

    pub fn symlink(&self, path: &RelativePath, target: &str) -> Result<(), RootError> {
        let components: Vec<&str> = path.components().collect();
        let display = path.to_string();
        let Some((leaf, parents)) = split_leaf(&components)? else {
            return Err(RootError::NotRegular { path: display });
        };
        self.with_directory(parents, true, |parent| {
            symlinkat(target, parent, leaf).map_err(|errno| classify(&display, errno, None))
        })
    }

    pub fn remove_file(&self, path: &RelativePath) -> Result<(), RootError> {
        let components: Vec<&str> = path.components().collect();
        let display = path.to_string();
        let Some((leaf, parents)) = split_leaf(&components)? else {
            return Err(RootError::NotRegular { path: display });
        };
        self.with_directory(parents, false, |parent| {
            let stat = statat(parent, leaf, AtFlags::SYMLINK_NOFOLLOW)
                .map_err(|errno| classify(&display, errno, None))?;
            if kind_of(stat.st_mode) == EntryKind::Directory {
                return Err(RootError::NotRegular { path: display.clone() });
            }
            unlinkat(parent, leaf, AtFlags::empty())
                .map_err(|errno| classify(&display, errno, None))
        })
    }

    pub fn remove_empty_directories_above(&self, path: &RelativePath) -> Result<(), RootError> {
        let mut current = path.parent();
        while let Some(directory) = current {
            let components: Vec<&str> = directory.components().collect();
            let Some((leaf, parents)) = split_leaf(&components)? else {
                break;
            };
            let removed = self.with_directory(parents, false, |parent| {
                match unlinkat(parent, leaf, AtFlags::REMOVEDIR) {
                    Ok(()) => Ok(true),
                    Err(Errno::NOTEMPTY | Errno::NOENT | Errno::NOTDIR | Errno::ACCESS) => {
                        Ok(false)
                    }
                    Err(errno) => Err(classify(directory.as_str(), errno, None)),
                }
            })?;
            if !removed {
                break;
            }
            current = directory.parent();
        }
        Ok(())
    }

    pub fn list_names(&self, components: &[&str], limit: usize) -> Result<Vec<String>, RootError> {
        let mut names = self.with_directory(components, false, |directory| {
            let descriptor = directory
                .try_clone_to_owned()
                .map_err(|source| RootError::Io { path: components.join("/"), source })?;
            list_directory(&descriptor)
        })?;
        names.sort();
        names.truncate(limit);
        Ok(names)
    }

    pub fn walk(
        &self,
        start: Option<&RelativePath>,
        limits: WalkLimits,
    ) -> Result<Walk, RootError> {
        self.walk_skipping(start, limits, &|_| false)
    }

    pub fn walk_skipping(
        &self,
        start: Option<&RelativePath>,
        limits: WalkLimits,
        skip: &dyn Fn(&str) -> bool,
    ) -> Result<Walk, RootError> {
        let mut walk = Walk::default();
        let start_components: Vec<&str> =
            start.map(|path| path.components().collect()).unwrap_or_default();
        let initial = self.with_directory(&start_components, false, |directory| {
            directory
                .try_clone_to_owned()
                .map_err(|source| RootError::Io { path: String::new(), source })
        })?;
        let mut frames: Vec<Frame> = Vec::new();
        match Frame::read(initial, start.cloned(), 0) {
            Some(frame) => frames.push(frame),
            None => walk.unreadable_directories += 1,
        }
        while let Some(frame) = frames.last_mut() {
            let Some(name) = frame.names.get(frame.next).cloned() else {
                frames.pop();
                continue;
            };
            frame.next += 1;
            if skip(&name) {
                walk.skipped_names += 1;
                continue;
            }
            let joined = match &frame.prefix {
                Some(base) => base.join(&name),
                None => RelativePath::parse(&name),
            };
            let Ok(path) = joined else {
                walk.skipped_names += 1;
                continue;
            };
            let Ok(status) = statat(&frame.directory, name.as_str(), AtFlags::SYMLINK_NOFOLLOW)
            else {
                walk.skipped_names += 1;
                continue;
            };
            if walk.entries.len() >= limits.max_entries {
                walk.truncated = true;
                return Ok(walk);
            }
            let metadata = Metadata::from_stat(&status);
            let depth = frame.depth;
            let child = if metadata.kind == EntryKind::Directory && depth < limits.max_depth {
                Some(openat(
                    &frame.directory,
                    name.as_str(),
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                ))
            } else {
                if metadata.kind == EntryKind::Directory {
                    walk.truncated = true;
                }
                None
            };
            walk.entries.push(WalkEntry { path: path.clone(), metadata });
            match child {
                Some(Ok(descriptor)) => match Frame::read(descriptor, Some(path), depth + 1) {
                    Some(next) => frames.push(next),
                    None => walk.unreadable_directories += 1,
                },
                Some(Err(_)) => walk.unreadable_directories += 1,
                None => {}
            }
        }
        Ok(walk)
    }

    fn with_directory<T>(
        &self,
        components: &[&str],
        create: bool,
        action: impl FnOnce(BorrowedFd<'_>) -> Result<T, RootError>,
    ) -> Result<T, RootError> {
        let mut current: Option<OwnedFd> = None;
        for (index, component) in components.iter().enumerate() {
            if !is_plain_name(component) {
                return Err(RootError::InvalidName { name: (*component).to_owned() });
            }
            let base = current.as_ref().map_or_else(|| self.directory.as_fd(), AsFd::as_fd);
            let prefix = components[..=index].join("/");
            current = Some(open_child_directory(base, component, create, &prefix)?);
        }
        match &current {
            Some(descriptor) => action(descriptor.as_fd()),
            None => action(self.directory.as_fd()),
        }
    }
}

struct Frame {
    directory: OwnedFd,
    prefix: Option<RelativePath>,
    names: Vec<String>,
    next: usize,
    depth: usize,
}

impl Frame {
    fn read(directory: OwnedFd, prefix: Option<RelativePath>, depth: usize) -> Option<Self> {
        let mut names = list_directory(&directory).ok()?;
        names.sort();
        Some(Self { directory, prefix, names, next: 0, depth })
    }
}

fn split_leaf<'a, 'b>(
    components: &'b [&'a str],
) -> Result<Option<(&'a str, &'b [&'a str])>, RootError> {
    let Some((leaf, parents)) = components.split_last() else {
        return Ok(None);
    };
    if !is_plain_name(leaf) {
        return Err(RootError::InvalidName { name: (*leaf).to_owned() });
    }
    Ok(Some((leaf, parents)))
}

fn open_child_directory(
    base: BorrowedFd<'_>,
    name: &str,
    create: bool,
    display: &str,
) -> Result<OwnedFd, RootError> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    match openat(base, name, flags, Mode::empty()) {
        Ok(descriptor) => Ok(descriptor),
        Err(Errno::NOENT) if create => {
            match mkdirat(base, name, Mode::from_raw_mode(0o755)) {
                Ok(()) | Err(Errno::EXIST) => {}
                Err(errno) => return Err(classify(display, errno, None)),
            }
            openat(base, name, flags, Mode::empty())
                .map_err(|errno| classify_open(base, name, display, errno))
        }
        Err(errno) => Err(classify_open(base, name, display, errno)),
    }
}

fn classify_open(base: BorrowedFd<'_>, name: &str, display: &str, errno: Errno) -> RootError {
    let kind = statat(base, name, AtFlags::SYMLINK_NOFOLLOW).ok().map(|stat| kind_of(stat.st_mode));
    if kind == Some(EntryKind::Symlink) {
        return RootError::Symlink { path: display.to_owned() };
    }
    classify(display, errno, kind)
}

fn list_directory(directory: &OwnedFd) -> Result<Vec<String>, RootError> {
    let mut reader = Dir::read_from(directory).map_err(|errno| io_error("directory", errno))?;
    let mut names = Vec::new();
    while let Some(entry) = reader.read() {
        let entry = entry.map_err(|errno| io_error("directory", errno))?;
        let bytes = entry.file_name().to_bytes();
        if bytes == b"." || bytes == b".." {
            continue;
        }
        match std::str::from_utf8(bytes) {
            Ok(name) => names.push(name.to_owned()),
            Err(_) => names.push(String::from_utf8_lossy(bytes).into_owned()),
        }
    }
    Ok(names)
}

fn temporary_name() -> String {
    let counter = TEMPORARY_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!(".sysora-write-{}-{counter}", std::process::id())
}

fn write_in(
    parent: BorrowedFd<'_>,
    leaf: &str,
    content: &[u8],
    executable: bool,
    mode: WriteMode,
    display: &str,
) -> Result<(), RootError> {
    match statat(parent, leaf, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => match (kind_of(stat.st_mode), mode) {
            (_, WriteMode::CreateNew) => {
                return Err(RootError::Exists { path: display.to_owned() });
            }
            (EntryKind::File, WriteMode::Replace) => {}
            (EntryKind::Symlink, WriteMode::Replace) => {
                return Err(RootError::Symlink { path: display.to_owned() });
            }
            (_, WriteMode::Replace) => {
                return Err(RootError::NotRegular { path: display.to_owned() });
            }
        },
        Err(Errno::NOENT) => {}
        Err(errno) => return Err(classify(display, errno, None)),
    }
    let temporary = temporary_name();
    let descriptor = openat(
        parent,
        temporary.as_str(),
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o600),
    )
    .map_err(|errno| classify(display, errno, None))?;
    let outcome = finish_write(parent, &temporary, leaf, descriptor, content, executable, mode);
    if outcome.is_err() {
        let _ = unlinkat(parent, temporary.as_str(), AtFlags::empty());
    }
    outcome.map_err(|error| match error {
        FinishError::Errno(errno) => classify(display, errno, None),
        FinishError::Io(source) => RootError::Io { path: display.to_owned(), source },
    })
}

enum FinishError {
    Errno(Errno),
    Io(io::Error),
}

fn finish_write(
    parent: BorrowedFd<'_>,
    temporary: &str,
    leaf: &str,
    descriptor: OwnedFd,
    content: &[u8],
    executable: bool,
    mode: WriteMode,
) -> Result<(), FinishError> {
    let mut file = File::from(descriptor);
    file.write_all(content).map_err(FinishError::Io)?;
    fchmod(&file, Mode::from_raw_mode(if executable { 0o755 } else { 0o644 }))
        .map_err(FinishError::Errno)?;
    drop(file);
    match mode {
        WriteMode::Replace => {
            rustix::fs::renameat(parent, temporary, parent, leaf).map_err(FinishError::Errno)?;
        }
        WriteMode::CreateNew => {
            linkat(parent, temporary, parent, leaf, AtFlags::empty())
                .map_err(FinishError::Errno)?;
            unlinkat(parent, temporary, AtFlags::empty()).map_err(FinishError::Errno)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::Path;

    use tempfile::TempDir;

    use super::{EntryKind, RootError, WalkLimits, WorkspaceRoot, WriteMode};
    use crate::path::RelativePath;

    fn rel(text: &str) -> RelativePath {
        RelativePath::parse(text).unwrap()
    }

    struct Arena {
        _directory: TempDir,
        outside: std::path::PathBuf,
        root: WorkspaceRoot,
        root_path: std::path::PathBuf,
    }

    fn arena() -> Arena {
        let directory = TempDir::new().unwrap();
        let outside = directory.path().join("outside");
        let root_path = directory.path().join("root");
        fs::create_dir(&outside).unwrap();
        fs::create_dir(&root_path).unwrap();
        fs::write(outside.join("secret.txt"), "secret").unwrap();
        let root = WorkspaceRoot::open(&root_path).unwrap();
        Arena { _directory: directory, outside, root, root_path }
    }

    fn outside_is_untouched(arena: &Arena) {
        let mut names: Vec<String> = fs::read_dir(&arena.outside)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["secret.txt"]);
        assert_eq!(fs::read_to_string(arena.outside.join("secret.txt")).unwrap(), "secret");
    }

    #[test]
    fn a_file_is_written_atomically_and_read_back() {
        let arena = arena();
        arena
            .root
            .write_file(&rel("src/deep/file.rs"), b"fn main() {}\n", false, WriteMode::CreateNew)
            .unwrap();
        assert_eq!(
            arena.root.read_file(&rel("src/deep/file.rs"), 1024).unwrap(),
            b"fn main() {}\n"
        );
        let names: Vec<_> = fs::read_dir(arena.root_path.join("src/deep"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 1, "no temporary file is left: {names:?}");
    }

    #[test]
    fn create_new_refuses_an_existing_file_and_replace_overwrites_it() {
        let arena = arena();
        let path = rel("a.txt");
        arena.root.write_file(&path, b"one", false, WriteMode::CreateNew).unwrap();
        let error = arena.root.write_file(&path, b"two", false, WriteMode::CreateNew).unwrap_err();
        assert!(matches!(error, RootError::Exists { .. }), "{error}");
        assert_eq!(arena.root.read_file(&path, 10).unwrap(), b"one");
        arena.root.write_file(&path, b"three", true, WriteMode::Replace).unwrap();
        assert_eq!(arena.root.read_file(&path, 10).unwrap(), b"three");
        let metadata = arena.root.metadata(&path).unwrap().unwrap();
        assert!(metadata.is_executable());
        assert_eq!(metadata.kind, EntryKind::File);
    }

    #[test]
    fn a_symlink_in_the_middle_of_a_path_is_never_followed() {
        let arena = arena();
        symlink(&arena.outside, arena.root_path.join("link")).unwrap();
        for operation in 0..5 {
            let path = rel("link/secret.txt");
            let result = match operation {
                0 => arena.root.read_file(&path, 100).map(|_| ()),
                1 => arena.root.write_file(&path, b"x", false, WriteMode::Replace),
                2 => arena.root.write_file(&rel("link/new.txt"), b"x", false, WriteMode::CreateNew),
                3 => arena.root.remove_file(&path),
                _ => arena.root.create_dir_all(&rel("link/sub")),
            };
            let error = result.unwrap_err();
            assert!(matches!(error, RootError::Symlink { .. }), "{operation}: {error}");
        }
        outside_is_untouched(&arena);
    }

    #[test]
    fn a_symlink_as_the_last_component_is_refused_for_every_operation() {
        let arena = arena();
        symlink(arena.outside.join("secret.txt"), arena.root_path.join("leaf")).unwrap();
        let path = rel("leaf");
        assert!(matches!(
            arena.root.read_file(&path, 100).unwrap_err(),
            RootError::Io { .. } | RootError::Symlink { .. }
        ));
        assert!(matches!(
            arena.root.write_file(&path, b"x", false, WriteMode::Replace).unwrap_err(),
            RootError::Symlink { .. }
        ));
        assert!(matches!(
            arena.root.write_file(&path, b"x", false, WriteMode::CreateNew).unwrap_err(),
            RootError::Exists { .. }
        ));
        arena.root.remove_file(&path).unwrap();
        assert!(!arena.root_path.join("leaf").exists());
        outside_is_untouched(&arena);
    }

    #[test]
    fn dangling_and_looping_symlinks_cannot_be_used_to_create_files_elsewhere() {
        let arena = arena();
        symlink(arena.outside.join("missing"), arena.root_path.join("dangling")).unwrap();
        symlink("loop", arena.root_path.join("loop")).unwrap();
        symlink("..", arena.root_path.join("up")).unwrap();
        for text in ["dangling/file", "loop/file", "up/outside/file", "up/up/file"] {
            let error =
                arena.root.write_file(&rel(text), b"x", false, WriteMode::CreateNew).unwrap_err();
            assert!(
                matches!(error, RootError::Symlink { .. } | RootError::NotDirectory { .. }),
                "{text}: {error}"
            );
        }
        outside_is_untouched(&arena);
    }

    #[test]
    fn a_directory_replaced_by_a_symlink_during_writes_never_leaks_outside() {
        let arena = arena();
        let root_path = arena.root_path.clone();
        let outside = arena.outside.clone();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = stop.clone();
        let swapper = std::thread::spawn(move || {
            while !flag.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = fs::remove_dir_all(root_path.join("d"));
                let _ = fs::create_dir(root_path.join("d"));
                let _ = fs::remove_dir_all(root_path.join("d"));
                let _ = symlink(&outside, root_path.join("d"));
                let _ = fs::remove_file(root_path.join("d"));
            }
        });
        let path = rel("d/file.txt");
        for _ in 0..2000 {
            let _ = arena.root.write_file(&path, b"payload", false, WriteMode::Replace);
            let _ = arena.root.write_file(&path, b"payload", false, WriteMode::CreateNew);
            let _ = arena.root.remove_file(&path);
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        swapper.join().unwrap();
        outside_is_untouched(&arena);
    }

    #[test]
    fn a_hard_link_keeps_the_old_content_when_the_file_is_replaced() {
        let arena = arena();
        let path = rel("tracked.txt");
        arena.root.write_file(&path, b"old", false, WriteMode::CreateNew).unwrap();
        fs::hard_link(arena.root_path.join("tracked.txt"), arena.outside.join("alias.txt"))
            .unwrap();
        arena.root.write_file(&path, b"new", false, WriteMode::Replace).unwrap();
        assert_eq!(fs::read_to_string(arena.outside.join("alias.txt")).unwrap(), "old");
        assert_eq!(arena.root.read_file(&path, 10).unwrap(), b"new");
        fs::remove_file(arena.outside.join("alias.txt")).unwrap();
        outside_is_untouched(&arena);
    }

    #[test]
    fn a_failed_write_leaves_no_temporary_file() {
        let arena = arena();
        fs::create_dir(arena.root_path.join("dir")).unwrap();
        let error =
            arena.root.write_file(&rel("dir"), b"x", false, WriteMode::Replace).unwrap_err();
        assert!(matches!(error, RootError::NotRegular { .. }), "{error}");
        let leftovers: Vec<_> = fs::read_dir(&arena.root_path)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".sysora-write"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn reads_are_bounded_and_refuse_special_files() {
        let arena = arena();
        arena.root.write_file(&rel("big"), &[7; 100], false, WriteMode::CreateNew).unwrap();
        let error = arena.root.read_file(&rel("big"), 99).unwrap_err();
        assert!(matches!(error, RootError::TooLarge { limit: 99, .. }), "{error}");
        assert_eq!(arena.root.read_file(&rel("big"), 100).unwrap().len(), 100);
        fs::create_dir(arena.root_path.join("dir")).unwrap();
        let error = arena.root.read_file(&rel("dir"), 100).unwrap_err();
        assert!(matches!(error, RootError::NotRegular { .. }), "{error}");
        let fifo = arena.root_path.join("fifo");
        rustix::fs::mknodat(
            rustix::fs::CWD,
            &fifo,
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::from_raw_mode(0o600),
            0,
        )
        .unwrap();
        let error = arena.root.read_file(&rel("fifo"), 100).unwrap_err();
        assert!(matches!(error, RootError::NotRegular { .. }), "{error}");
    }

    #[test]
    fn missing_paths_report_not_found_and_metadata_says_none() {
        let arena = arena();
        assert!(matches!(
            arena.root.read_file(&rel("nothing/here"), 10).unwrap_err(),
            RootError::NotFound { .. }
        ));
        assert_eq!(arena.root.metadata(&rel("nothing/here")).unwrap(), None);
        assert_eq!(arena.root.metadata(&rel("nothing")).unwrap(), None);
    }

    #[test]
    fn metadata_reports_symlinks_without_following_them() {
        let arena = arena();
        symlink(arena.outside.join("secret.txt"), arena.root_path.join("leaf")).unwrap();
        let metadata = arena.root.metadata(&rel("leaf")).unwrap().unwrap();
        assert_eq!(metadata.kind, EntryKind::Symlink);
        assert_eq!(
            arena.root.read_link(&rel("leaf")).unwrap(),
            arena.outside.join("secret.txt").display().to_string()
        );
    }

    #[test]
    fn components_are_checked_again_at_the_lowest_layer() {
        let arena = arena();
        for bad in [vec![".."], vec!["a", ".."], vec!["a/b"], vec![""], vec!["a\0b"]] {
            let error = arena.root.metadata_of(&bad).unwrap_err();
            assert!(matches!(error, RootError::InvalidName { .. }), "{bad:?}: {error}");
            let error = arena.root.read_file_of(&bad, 10).unwrap_err();
            assert!(matches!(error, RootError::InvalidName { .. }), "{bad:?}: {error}");
        }
    }

    #[test]
    fn remove_deletes_files_and_then_the_directories_left_empty() {
        let arena = arena();
        arena.root.write_file(&rel("a/b/c.txt"), b"x", false, WriteMode::CreateNew).unwrap();
        arena.root.write_file(&rel("a/keep.txt"), b"x", false, WriteMode::CreateNew).unwrap();
        arena.root.remove_file(&rel("a/b/c.txt")).unwrap();
        arena.root.remove_empty_directories_above(&rel("a/b/c.txt")).unwrap();
        assert!(!arena.root_path.join("a/b").exists());
        assert!(arena.root_path.join("a/keep.txt").exists());
        assert!(matches!(
            arena.root.remove_file(&rel("a/b/c.txt")).unwrap_err(),
            RootError::NotFound { .. }
        ));
    }

    #[test]
    fn walking_lists_entries_in_order_without_following_symlinks() {
        let arena = arena();
        arena.root.write_file(&rel("b.txt"), b"1", false, WriteMode::CreateNew).unwrap();
        arena.root.write_file(&rel("a/z.txt"), b"1", false, WriteMode::CreateNew).unwrap();
        arena.root.write_file(&rel("a/y.txt"), b"1", false, WriteMode::CreateNew).unwrap();
        symlink(&arena.outside, arena.root_path.join("link")).unwrap();
        fs::create_dir(arena.root_path.join(".git")).unwrap();
        fs::write(arena.root_path.join(".git/config"), "x").unwrap();
        let walk = arena.root.walk(None, WalkLimits::default()).unwrap();
        let names: Vec<_> = walk.entries.iter().map(|entry| entry.path.to_string()).collect();
        assert_eq!(names, ["a", "a/y.txt", "a/z.txt", "b.txt", "link"]);
        assert_eq!(walk.skipped_names, 1);
        assert!(!walk.truncated);
        let link = walk.entries.iter().find(|entry| entry.path.as_str() == "link").unwrap();
        assert_eq!(link.metadata.kind, EntryKind::Symlink);
    }

    #[test]
    fn walking_stops_at_its_limits_and_says_so() {
        let arena = arena();
        for index in 0..10 {
            arena
                .root
                .write_file(&rel(&format!("f{index}.txt")), b"1", false, WriteMode::CreateNew)
                .unwrap();
        }
        let walk = arena.root.walk(None, WalkLimits { max_entries: 4, max_depth: 8 }).unwrap();
        assert_eq!(walk.entries.len(), 4);
        assert!(walk.truncated);
        arena.root.write_file(&rel("d1/d2/d3/file"), b"1", false, WriteMode::CreateNew).unwrap();
        let shallow = arena.root.walk(None, WalkLimits { max_entries: 100, max_depth: 1 }).unwrap();
        assert!(shallow.truncated);
        assert!(shallow.entries.iter().any(|entry| entry.path.as_str() == "d1/d2"));
        assert!(!shallow.entries.iter().any(|entry| entry.path.as_str() == "d1/d2/d3"));
    }

    #[test]
    fn walking_a_subdirectory_returns_paths_below_the_root() {
        let arena = arena();
        arena.root.write_file(&rel("a/b/c.txt"), b"1", false, WriteMode::CreateNew).unwrap();
        let walk = arena.root.walk(Some(&rel("a")), WalkLimits::default()).unwrap();
        let names: Vec<_> = walk.entries.iter().map(|entry| entry.path.to_string()).collect();
        assert_eq!(names, ["a/b", "a/b/c.txt"]);
    }

    #[test]
    fn creating_a_root_refuses_an_existing_directory() {
        let directory = TempDir::new().unwrap();
        let target = directory.path().join("fresh");
        let root = WorkspaceRoot::create(&target).unwrap();
        assert_eq!(root.path(), fs::canonicalize(&target).unwrap());
        assert!(matches!(WorkspaceRoot::create(&target).unwrap_err(), RootError::Exists { .. }));
        assert!(WorkspaceRoot::open(Path::new("/definitely/not/here")).is_err());
    }
}
