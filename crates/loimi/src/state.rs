//! Pin and serialize access to owner-only state directories.
use std::{
    fs::{self, File},
    io,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};
/// Only for reserved staging names under the exclusive private directory lock.
pub(crate) fn staging_file(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    // A crash before rename leaves an uncommitted file. Never truncate it in place.
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

/// The supervisor, the authenticated HTTP handler and the CLI share one ledger.
/// Relative network state paths follow the process working directory.
pub fn governance(network_state: &Path) -> io::Result<(File, PathBuf)> {
    private_dir(&std::path::absolute(network_state)?.with_file_name("governance"))
}

pub fn private_dir(path: &Path) -> io::Result<(File, PathBuf)> {
    if !path.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e),
    }
    let original = fs::symlink_metadata(path)?;
    if !original.is_dir() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let file = File::open(path)?;
    let meta = file.metadata()?;
    if meta.uid() != fs::metadata("/proc/self")?.uid()
        || meta.mode() & 0o077 != 0
        || meta.ino() != original.ino()
        || meta.dev() != original.dev()
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    file.try_lock()?;
    use std::os::fd::AsRawFd;
    let pinned = PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()));
    Ok((file, pinned))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn staging_recovers_without_truncating_the_committed_file() {
        let root = tempfile::tempdir().unwrap();
        let committed = root.path().join("committed");
        let tmp = root.path().join("staging");
        fs::write(&committed, b"ok").unwrap();
        fs::hard_link(&committed, &tmp).unwrap();
        staging_file(&tmp).unwrap();
        assert_eq!(fs::read(committed).unwrap(), b"ok");
        assert!(fs::read(tmp).unwrap().is_empty());
    }
    #[test]
    fn state_is_exclusive_private_and_pinned() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("state");
        let (guard, pinned) = private_dir(&path).unwrap();
        assert!(private_dir(&path).is_err());
        let renamed = root.path().join("renamed");
        fs::rename(&path, &renamed).unwrap();
        fs::write(pinned.join("proof"), b"ok").unwrap();
        assert!(renamed.join("proof").exists());
        drop(guard);
        std::os::unix::fs::symlink(&renamed, &path).unwrap();
        assert!(private_dir(&path).is_err());
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&renamed, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(private_dir(&renamed).is_err());
    }
}
