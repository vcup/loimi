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

/// Ensure `path` exists as an owner-only (0700) directory owned by this user.
/// Unlike [`private_dir`] this holds no lock; callers that need serialized
/// access use [`private_dir`] instead.
pub fn ensure_private_dir(path: &Path) -> io::Result<()> {
    if !path.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // Create missing parents with the same owner-only mode so a fresh host can
    // derive a state directory under a state root that does not exist yet.
    let mut builder = fs::DirBuilder::new();
    builder.mode(0o700).recursive(true);
    match builder.create(path) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e),
    }
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.uid() != fs::metadata("/proc/self")?.uid() || meta.mode() & 0o077 != 0
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

/// Resolve the management state directory (accounts, sessions, TLS material,
/// bootstrap token) without creating it.
///
/// Resolution order: explicit `management.state-dir` (absolute, validated at
/// parse time); the absolute parent directory of `network.state-path` plus
/// `management`; otherwise the configuration file's parent plus
/// `.loomi-state`. A relative `network.state-path` is resolved against the
/// configuration file's directory, never the process working directory, so a
/// service and a remote operator derive the same directory. An empty
/// `network.state-path` (rejected by validation) has no directory to derive
/// from and falls back to the configuration directory default.
pub fn management_dir_path(
    config: &loimi_core::config::Config,
    config_path: Option<&Path>,
) -> io::Result<PathBuf> {
    if let Some(dir) = &config.management.state_dir {
        return Ok(dir.clone());
    }
    let config_dir = config_path
        .and_then(Path::parent)
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let config_dir = std::path::absolute(&config_dir)?;
    let state = &config.network.state_path;
    let parent = if state.as_os_str().is_empty() {
        // An empty state path has no directory to derive from; configuration
        // validation rejects it, but the fallback must not silently walk up
        // from the configuration directory.
        None
    } else if state.is_absolute() {
        state.parent().map(Path::to_path_buf)
    } else {
        Some(
            config_dir
                .join(state)
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default(),
        )
    };
    if let Some(parent) = parent.filter(|p| p.is_absolute()) {
        return Ok(parent.join("management"));
    }
    Ok(config_dir.join(".loomi-state"))
}

/// Same as [`management_dir_path`], creating the directory 0700 if needed.
pub fn management_dir(
    config: &loimi_core::config::Config,
    config_path: Option<&Path>,
) -> io::Result<PathBuf> {
    let path = management_dir_path(config, config_path)?;
    ensure_private_dir(&path)?;
    Ok(path)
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
    fn management_dir_resolution_prefers_explicit_then_network_state_then_config() {
        let root = tempfile::tempdir().unwrap();
        let config_path = root.path().join("etc").join("loimi.kdl");
        let parse = |extra: &str| {
            loimi_core::Config::parse(&format!(
                "schema 1\nmanagement {{ listen \"127.0.0.1:8787\"; token \"0123456789abcdef0123456789abcdef\"; {extra} }}\ndns {{ upstream \"192.0.2.1:53\"; }}\nnetwork {{ state-path \"{}\" }}\n",
                root.path().join("var").join("network-state.toml").display()
            ))
            .unwrap()
        };
        let explicit = parse(&format!(
            "state-dir \"{}\";",
            root.path().join("explicit").display()
        ));
        assert_eq!(
            management_dir_path(&explicit, Some(&config_path)).unwrap(),
            root.path().join("explicit")
        );
        let derived = parse("");
        assert_eq!(
            management_dir_path(&derived, Some(&config_path)).unwrap(),
            root.path().join("var").join("management")
        );
        // A relative network.state-path follows the configuration directory.
        let mut relative = parse("");
        relative.network.state_path = PathBuf::from("state.toml");
        assert_eq!(
            management_dir_path(&relative, Some(&config_path)).unwrap(),
            root.path().join("etc").join("management")
        );
        // An empty state path (rejected by validation) falls back to the
        // configuration directory's private default instead of walking up.
        let mut empty = parse("");
        empty.network.state_path = PathBuf::new();
        assert_eq!(
            management_dir_path(&empty, Some(&config_path)).unwrap(),
            root.path().join("etc").join(".loomi-state")
        );
        let created = management_dir(&derived, Some(&config_path)).unwrap();
        assert!(created.is_dir());
        assert_eq!(fs::metadata(&created).unwrap().mode() & 0o777, 0o700);
    }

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
