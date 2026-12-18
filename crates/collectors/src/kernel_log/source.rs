use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use rustix::fs::{Mode, OFlags};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Start {
    Beginning,
    End,
}

pub(crate) trait Source: Send {
    fn read_record(&mut self, buffer: &mut [u8]) -> io::Result<usize>;
}

pub(crate) trait Opener: Send {
    fn open(&self, path: &Path, start: Start) -> io::Result<Box<dyn Source>>;
}

#[derive(Debug, Default)]
pub(crate) struct Device;

impl Opener for Device {
    fn open(&self, path: &Path, start: Start) -> io::Result<Box<dyn Source>> {
        let descriptor = rustix::fs::open(
            path,
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        let mut file = File::from(descriptor);
        if start == Start::End {
            file.seek(SeekFrom::End(0))?;
        }
        Ok(Box::new(file))
    }
}

impl Source for File {
    fn read_record(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.read(buffer)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::ErrorKind;

    use super::{Device, Opener, Start};

    #[test]
    fn opening_at_the_end_skips_what_the_log_already_holds() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kmsg");
        fs::write(&path, "old").unwrap();
        let mut source = Device.open(&path, Start::End).unwrap();
        let mut buffer = [0_u8; 16];
        assert_eq!(source.read_record(&mut buffer).unwrap(), 0);
    }

    #[test]
    fn opening_at_the_beginning_reads_from_the_first_byte() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kmsg");
        fs::write(&path, "old").unwrap();
        let mut source = Device.open(&path, Start::Beginning).unwrap();
        let mut buffer = [0_u8; 16];
        let length = source.read_record(&mut buffer).unwrap();
        assert_eq!(&buffer[..length], b"old");
    }

    #[test]
    fn a_missing_device_is_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let error = Device.open(&dir.path().join("kmsg"), Start::End).err().unwrap();
        assert_eq!(error.kind(), ErrorKind::NotFound);
    }

    #[test]
    fn an_unreadable_device_is_permission_denied_when_permissions_apply() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kmsg");
        fs::write(&path, "x").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::File::open(&path).is_ok() {
            return;
        }
        let error = Device.open(&path, Start::End).err().unwrap();
        assert_eq!(error.kind(), ErrorKind::PermissionDenied);
    }
}
