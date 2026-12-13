//! Exclusive lease-file lock held across LAN startup, operation and cleanup.
//! A competing service must fail before touching leases, forwarding or sockets.
use crate::Error;
use std::{
    fs::{File, OpenOptions},
    os::fd::AsRawFd,
    path::{Path, PathBuf},
};

/// Lock file for a lease file: `<lease_path>.lock` (suffixed, never replacing an
/// extension, so `leases.toml` and `leases.toml.lock` are visibly one pair).
pub fn lock_path(lease_path: &Path) -> PathBuf {
    let mut name = lease_path.as_os_str().to_owned();
    name.push(".lock");
    PathBuf::from(name)
}

/// An exclusive advisory lock on the slice's lock file.
///
/// Dropping the value closes the descriptor, and closing is what releases the
/// `flock`; there is no explicit unlock to forget.
#[derive(Debug)]
pub struct LeaseLock {
    /// Held only for its descriptor: the `flock` lives as long as this `File`.
    _file: File,
    path: PathBuf,
}

impl LeaseLock {
    /// Takes the lock without waiting.
    ///
    /// * kind `lan_already_running` — another open file description holds it: a
    ///   second `loimi` process, or a second `LanService` in this process. The
    ///   caller owns nothing and must not touch the lease book, forwarding or a
    ///   socket.
    /// * kind `lease_lock` — the lock file itself cannot be created or opened.
    pub fn try_acquire(lease_path: &Path) -> Result<Self, Error> {
        let path = lock_path(lease_path);
        if let Some(parent) = path.parent().filter(|item| !item.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|error| {
                Error::new("lan_lock", format!("{}: {error}", parent.display()))
                    .with_kind("lease_lock")
            })?;
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|error| {
                Error::new("lan_lock", format!("{}: {error}", path.display()))
                    .with_kind("lease_lock")
            })?;
        // SAFETY: `file` is live for the whole call and stays open inside the
        // returned guard, which is what holds the lock until it drops.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let error = std::io::Error::last_os_error();
            return Err(if error.kind() == std::io::ErrorKind::WouldBlock {
                Error::new(
                    "lan_lock",
                    format!(
                        "{} is held by another loimi process; one gateway serves one lease file",
                        path.display()
                    ),
                )
                .with_kind("lan_already_running")
            } else {
                Error::new("lan_lock", format!("{}: {error}", path.display()))
                    .with_kind("lease_lock")
            });
        }
        Ok(Self { _file: file, path })
    }

    /// The lock file this guard holds.
    pub fn path(&self) -> &Path {
        &self.path
    }
}
