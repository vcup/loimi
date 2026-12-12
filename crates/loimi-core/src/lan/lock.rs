//! Cross-process lease lock: one gateway per lease file.
//!
//! The LAN slice owns machine-global state — one nftables table `ip loimi`,
//! `net.ipv4.ip_forward`, and ports 67/53 — while its lifecycle state (phase,
//! transaction mutex) is per process. Two `loimi` processes configured with the
//! same lease file would therefore both believe they own that state: the second
//! one *adopts* the existing table (adoption is idempotent by design, so no
//! second table appears), fails to bind the ports the first one already holds,
//! and its bind-failure unwind calls `NatController::remove` — which deletes the
//! table the first process is still forwarding through. The first process keeps
//! reporting `运行中` while its masquerade rule is gone.
//!
//! [`LeaseLock`] closes that hole with an advisory `flock(2)` on
//! `<lease_path>.lock`. The lease file is what names the slice's durable state,
//! so it is also the identity of "the gateway serving this pool": two processes
//! may not serve one pool, and a gateway that wants to serve a second pool must
//! be given a second lease file (and, in practice, a second interface and
//! nftables table).
//!
//! The lock is taken **non-blocking**: a second process is refused
//! (`lan_already_running`) instead of queueing behind a gateway it cannot serve
//! anyway. `LanService` acquires it before the lease book, nftables or a socket
//! is touched and holds it until a `stop` has confirmed it released everything
//! it owned, so a refused start owns nothing. The kernel drops the lock when the
//! descriptor closes, which is what makes a crashed or killed gateway leave no
//! stale lock behind.
//!
//! The lock is advisory: it orders `loimi` processes against each other, not
//! against `nft`, `dnsmasq`, or an operator with `ip` in hand.
//!
//! Two boundaries are deliberate:
//!
//! * the *lifecycle* owner holds the guard, not the lease store and not
//!   [`crate::lan::nat::NatController`]. A `status` probe, a lease read and a
//!   `remove` on a stopped slice therefore never contend with a running
//!   gateway — only a second `start` does;
//! * the guard ends when it is dropped. `LanService` drops it on a confirmed
//!   `stop` (or a fully unwound failed `start`) and keeps it otherwise, so a
//!   gateway that may still own a table is not replaced by one that would adopt
//!   and delete it. Dropping a *running* `LanService` also drops the guard: the
//!   in-process lifecycle ends with the owner, exactly like a process exit.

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
    ///   caller owns nothing and must not touch the lease book, nftables or a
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
